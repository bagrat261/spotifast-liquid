//! Windows system global hotkey listener backed by `RegisterHotKey`.
//!
//! Runs a dedicated blocking Win32 thread message loop (`GetMessageW`) with no
//! polling and no keyboard hooks. Two slots are managed: slot `0` (previous
//! track) and slot `1` (next track). Every registration sets `MOD_NOREPEAT` so
//! held keys fire once, assigns a fresh monotonic Win32 hotkey ID so stale
//! queued `WM_HOTKEY` messages are ignored after rebinding or unregistering,
//! and registers replacements before removing the old binding so conflicts
//! leave the previous shortcut intact.

use std::fmt;
use std::io;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_QUOTA, GetLastError,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY, WM_QUIT,
};

use super::{Binding, Event};

/// Two fixed slots: `0` for previous track, `1` for next track.
const SLOT_COUNT: usize = 2;

/// Win32 reserves application-defined hotkey IDs in `0x0000..=0xBFFF`. Start
/// at `1` so zeroed messages never collide with an active registration.
const FIRST_HOTKEY_ID: i32 = 1;
const MAX_HOTKEY_ID: i32 = 0xBFFF;

/// Private thread message waking the blocking `GetMessageW` loop to drain
/// pending registration updates from the command channel.
const WM_SYNC_HOTKEYS: u32 = WM_APP + 1;

enum Command {
    Set {
        slot: usize,
        binding: Option<Binding>,
    },
}

/// Active Windows global hotkey listener running on a dedicated OS thread.
pub(crate) struct Listener {
    cmd_tx: Option<Sender<Command>>,
    events: Receiver<Event>,
    stopping: Arc<AtomicBool>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Listener>();
};

impl fmt::Debug for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Listener")
            .field("thread_id", &self.thread_id)
            .field("stopping", &self.stopping.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Listener {
    /// Spawns the dedicated Windows message-loop thread and waits until its
    /// Win32 message queue is ready to receive commands.
    ///
    /// `wake` is invoked whenever an [`Event`] is queued for [`Self::try_recv`].
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the OS thread cannot be spawned or exits before
    /// its message queue is initialized.
    pub(crate) fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);

        let thread = thread::Builder::new()
            .name("spotifast-hotkeys".to_owned())
            .spawn(move || {
                run_message_loop(cmd_rx, event_tx, wake, worker_stopping, ready_tx);
            })?;

        match ready_rx.recv() {
            Ok(thread_id) => Ok(Self {
                cmd_tx: Some(cmd_tx),
                events,
                stopping,
                thread_id,
                thread: Some(thread),
            }),
            Err(_) => {
                let _ = thread.join();
                Err(io::Error::other(
                    "windows global hotkey thread exited before message queue initialization",
                ))
            }
        }
    }

    /// Queues a registration update for `slot` (`0` = previous, `1` = next).
    ///
    /// Passing `None` unregisters the slot. Returns `true` when the request is
    /// accepted by the worker thread, or `false` if `slot` is out of range or
    /// the worker thread is no longer running.
    pub(crate) fn set(&self, slot: usize, binding: Option<Binding>) -> bool {
        if slot >= SLOT_COUNT || self.stopping.load(Ordering::Acquire) {
            return false;
        }
        let Some(cmd_tx) = &self.cmd_tx else {
            return false;
        };
        if cmd_tx.send(Command::Set { slot, binding }).is_err() {
            return false;
        }

        // SAFETY: `self.thread_id` belongs to our live worker thread whose
        // JoinHandle is still held by `self`, preventing OS TID reuse.
        let posted = unsafe { PostThreadMessageW(self.thread_id, WM_SYNC_HOTKEYS, 0, 0) };
        if posted != 0 {
            return true;
        }

        // SAFETY: Reads this thread's last Win32 error code immediately after
        // PostThreadMessageW returned 0.
        let err = unsafe { GetLastError() };
        // If the thread's queue hit Windows' posted-message quota, queued
        // messages are already pending and will wake the loop to drain `cmd_rx`.
        err == ERROR_NOT_ENOUGH_QUOTA
    }

    /// Returns the next pending hotkey [`Event`] without blocking.
    #[must_use]
    pub(crate) fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.cmd_tx.take();

        // SAFETY: `self.thread` still owns the thread handle, so `thread_id`
        // cannot have been recycled by Windows yet. Posting WM_QUIT wakes a
        // blocking GetMessageW call cleanly.
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }

        if let Some(handle) = self.thread.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveRegistration {
    id: i32,
    binding: Binding,
}

trait HotkeyBackend {
    fn register(&mut self, id: i32, modifiers: u32, vk: u32) -> Result<(), u32>;
    fn unregister(&mut self, id: i32);
}

struct Win32Backend;

impl HotkeyBackend for Win32Backend {
    fn register(&mut self, id: i32, modifiers: u32, vk: u32) -> Result<(), u32> {
        // SAFETY: Null HWND associates the hotkey with the calling worker
        // thread; `id` is within the valid 1..=0xBFFF application range.
        let ok = unsafe { RegisterHotKey(ptr::null_mut(), id, modifiers, vk) };
        if ok != 0 {
            Ok(())
        } else {
            // SAFETY: Reads the Win32 error set by the failed RegisterHotKey call.
            Err(unsafe { GetLastError() })
        }
    }

    fn unregister(&mut self, id: i32) {
        // SAFETY: Null HWND matches the thread-associated registration for `id`.
        unsafe {
            UnregisterHotKey(ptr::null_mut(), id);
        }
    }
}

struct Registry<B: HotkeyBackend> {
    backend: B,
    slots: [Option<ActiveRegistration>; SLOT_COUNT],
    next_id: i32,
}

impl<B: HotkeyBackend> Registry<B> {
    fn new(backend: B) -> Self {
        Self {
            backend,
            slots: [None; SLOT_COUNT],
            next_id: FIRST_HOTKEY_ID,
        }
    }

    fn apply_set(&mut self, slot: usize, target: Option<Binding>) -> Event {
        if slot >= SLOT_COUNT {
            return Event::Failed(slot, ERROR_INVALID_PARAMETER);
        }

        let Some(binding) = target else {
            if let Some(old) = self.slots[slot].take() {
                self.backend.unregister(old.id);
            }
            return Event::Registered(slot, None);
        };

        if binding.vk == 0 {
            return Event::Failed(slot, ERROR_INVALID_PARAMETER);
        }

        if let Some(current) = &mut self.slots[slot]
            && same_effective_hotkey(current.binding, binding)
        {
            current.binding = binding;
            return Event::Registered(slot, Some(binding));
        }

        let new_id = self.alloc_id();
        let modifiers = binding.modifiers | MOD_NOREPEAT;
        if let Err(err) = self.backend.register(new_id, modifiers, binding.vk) {
            // Keep any previous registration on `slot` untouched on conflict or error.
            return Event::Failed(slot, err);
        }

        let previous = self.slots[slot].replace(ActiveRegistration {
            id: new_id,
            binding,
        });
        if let Some(old) = previous {
            self.backend.unregister(old.id);
        }

        Event::Registered(slot, Some(binding))
    }

    fn slot_for_id(&self, id: i32) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.is_some_and(|reg| reg.id == id))
    }

    fn unregister_all(&mut self) {
        for slot in &mut self.slots {
            if let Some(old) = slot.take() {
                self.backend.unregister(old.id);
            }
        }
    }

    fn alloc_id(&mut self) -> i32 {
        loop {
            let candidate = self.next_id;
            self.next_id = if candidate >= MAX_HOTKEY_ID {
                FIRST_HOTKEY_ID
            } else {
                candidate + 1
            };
            if !self
                .slots
                .iter()
                .any(|slot| slot.is_some_and(|reg| reg.id == candidate))
            {
                return candidate;
            }
        }
    }
}

impl<B: HotkeyBackend> Drop for Registry<B> {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

fn same_effective_hotkey(a: Binding, b: Binding) -> bool {
    a.vk == b.vk && (a.modifiers | MOD_NOREPEAT) == (b.modifiers | MOD_NOREPEAT)
}

fn emit(event_tx: &Sender<Event>, wake: &impl Fn(), event: Event) -> bool {
    if event_tx.send(event).is_err() {
        return false;
    }
    wake();
    true
}

fn drain_commands<B: HotkeyBackend>(
    cmd_rx: &Receiver<Command>,
    registry: &mut Registry<B>,
    event_tx: &Sender<Event>,
    wake: &impl Fn(),
    stopping: &AtomicBool,
) -> bool {
    if stopping.load(Ordering::Acquire) {
        return false;
    }
    loop {
        match cmd_rx.try_recv() {
            Ok(Command::Set { slot, binding }) => {
                let event = registry.apply_set(slot, binding);
                if !emit(event_tx, wake, event) {
                    return false;
                }
            }
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
        if stopping.load(Ordering::Acquire) {
            return false;
        }
    }
}

fn run_message_loop<F>(
    cmd_rx: Receiver<Command>,
    event_tx: Sender<Event>,
    wake: F,
    stopping: Arc<AtomicBool>,
    ready_tx: mpsc::SyncSender<u32>,
) where
    F: Fn(),
{
    let mut msg = MSG::default();
    // SAFETY: `msg` points to valid initialized memory; calling PeekMessageW
    // with a null HWND creates this thread's Win32 message queue before we
    // publish the thread ID to `Listener::start`.
    unsafe {
        PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }

    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { GetCurrentThreadId() };
    if ready_tx.send(thread_id).is_err() {
        return;
    }

    let mut registry = Registry::new(Win32Backend);

    loop {
        // SAFETY: `msg` points to valid initialized memory; a null HWND pumps
        // all thread messages and blocks until a message arrives.
        let status = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if status <= 0 {
            if status < 0 {
                // SAFETY: Reads the Win32 error code for the failed GetMessageW.
                let err = unsafe { GetLastError() };
                log::warn!("global hotkey GetMessageW failed with win32 error {err}");
            }
            break;
        }

        // Process queued registration changes before handling WM_HOTKEY so a
        // press queued ahead of a rebind or unregister cannot fire for a stale ID.
        if !drain_commands(&cmd_rx, &mut registry, &event_tx, &wake, &stopping) {
            break;
        }

        if msg.message != WM_HOTKEY {
            continue;
        }
        let Ok(id) = i32::try_from(msg.wParam) else {
            continue;
        };
        if let Some(slot) = registry.slot_for_id(id)
            && !emit(&event_tx, &wake, Event::Pressed(slot))
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_F19, VK_F20, VK_F21, VK_F22, VK_F23, VK_F24,
    };

    use super::*;

    /// Serializes real Win32 `RegisterHotKey` tests so parallel test threads do
    /// not race over the same global virtual-key combinations.
    static WIN32_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[derive(Debug, PartialEq, Eq)]
    enum BackendOp {
        Register { id: i32, modifiers: u32, vk: u32 },
        Unregister { id: i32 },
    }

    #[derive(Default)]
    struct FakeBackend {
        active_by_id: HashMap<i32, (u32, u32)>,
        external_conflicts: HashSet<(u32, u32)>,
        ops: Vec<BackendOp>,
    }

    impl FakeBackend {
        fn add_conflict(&mut self, binding: Binding) {
            self.external_conflicts
                .insert((binding.modifiers | MOD_NOREPEAT, binding.vk));
        }
    }

    impl HotkeyBackend for FakeBackend {
        fn register(&mut self, id: i32, modifiers: u32, vk: u32) -> Result<(), u32> {
            self.ops.push(BackendOp::Register { id, modifiers, vk });
            let key = (modifiers, vk);
            if self.external_conflicts.contains(&key)
                || self.active_by_id.values().any(|existing| *existing == key)
            {
                return Err(ERROR_HOTKEY_ALREADY_REGISTERED);
            }
            self.active_by_id.insert(id, key);
            Ok(())
        }

        fn unregister(&mut self, id: i32) {
            self.ops.push(BackendOp::Unregister { id });
            self.active_by_id.remove(&id);
        }
    }

    fn binding(modifiers: u32, vk: u16) -> Binding {
        Binding {
            modifiers,
            vk: u32::from(vk),
        }
    }

    #[test]
    fn registry_enforces_mod_norepeat_and_distinct_slot_ids() {
        let mut reg = Registry::new(FakeBackend::default());
        let prev = binding(MOD_CONTROL | MOD_ALT, VK_F19);
        let next = binding(MOD_CONTROL | MOD_ALT, VK_F20);

        match reg.apply_set(0, Some(prev)) {
            Event::Registered(0, Some(b)) => assert_eq!(b, prev),
            _ => panic!("expected Registered for slot 0"),
        }
        match reg.apply_set(1, Some(next)) {
            Event::Registered(1, Some(b)) => assert_eq!(b, next),
            _ => panic!("expected Registered for slot 1"),
        }

        assert_eq!(reg.slot_for_id(1), Some(0));
        assert_eq!(reg.slot_for_id(2), Some(1));
        assert_eq!(
            reg.backend.ops,
            vec![
                BackendOp::Register {
                    id: 1,
                    modifiers: MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    vk: u32::from(VK_F19),
                },
                BackendOp::Register {
                    id: 2,
                    modifiers: MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    vk: u32::from(VK_F20),
                },
            ]
        );
    }

    #[test]
    fn registry_preserves_old_binding_when_replacement_conflicts() {
        let mut backend = FakeBackend::default();
        let old = binding(MOD_CONTROL | MOD_ALT, VK_F19);
        let taken = binding(MOD_CONTROL | MOD_ALT, VK_F20);
        backend.add_conflict(taken);

        let mut reg = Registry::new(backend);
        assert!(matches!(
            reg.apply_set(0, Some(old)),
            Event::Registered(0, Some(b)) if b == old
        ));
        let old_id = reg.slots[0].expect("slot 0 should be active").id;

        match reg.apply_set(0, Some(taken)) {
            Event::Failed(0, code) => assert_eq!(code, ERROR_HOTKEY_ALREADY_REGISTERED),
            _ => panic!("expected Failed on conflicting replacement"),
        }

        assert_eq!(reg.slot_for_id(old_id), Some(0));
        assert!(
            reg.backend.active_by_id.contains_key(&old_id),
            "old hotkey ID must remain registered in backend"
        );
        assert!(
            !reg.backend
                .ops
                .iter()
                .any(|op| matches!(op, BackendOp::Unregister { .. })),
            "failed replacement must never unregister the previous binding"
        );
    }

    #[test]
    fn registry_rebind_registers_before_unregistering_and_invalidates_stale_id() {
        let mut reg = Registry::new(FakeBackend::default());
        let first = binding(MOD_CONTROL | MOD_ALT, VK_F19);
        let second = binding(MOD_CONTROL | MOD_ALT, VK_F20);

        assert!(matches!(
            reg.apply_set(0, Some(first)),
            Event::Registered(0, Some(b)) if b == first
        ));
        let first_id = reg.slots[0].expect("slot 0 should be active").id;

        assert!(matches!(
            reg.apply_set(0, Some(second)),
            Event::Registered(0, Some(b)) if b == second
        ));
        let second_id = reg.slots[0].expect("slot 0 should be active").id;
        assert_ne!(first_id, second_id);
        assert_eq!(reg.slot_for_id(first_id), None);
        assert_eq!(reg.slot_for_id(second_id), Some(0));

        assert_eq!(
            reg.backend.ops,
            vec![
                BackendOp::Register {
                    id: first_id,
                    modifiers: MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    vk: u32::from(VK_F19),
                },
                BackendOp::Register {
                    id: second_id,
                    modifiers: MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    vk: u32::from(VK_F20),
                },
                BackendOp::Unregister { id: first_id },
            ]
        );

        // Rebinding back to the first combo gets a third ID so any stale
        // WM_HOTKEY carrying `first_id` still cannot match.
        assert!(matches!(
            reg.apply_set(0, Some(first)),
            Event::Registered(0, Some(b)) if b == first
        ));
        let third_id = reg.slots[0].expect("slot 0 should be active").id;
        assert_ne!(third_id, first_id);
        assert_ne!(third_id, second_id);
        assert_eq!(reg.slot_for_id(first_id), None);
        assert_eq!(reg.slot_for_id(second_id), None);
        assert_eq!(reg.slot_for_id(third_id), Some(0));
    }

    #[test]
    fn registry_same_effective_binding_is_idempotent() {
        let mut reg = Registry::new(FakeBackend::default());
        let plain = binding(MOD_CONTROL | MOD_ALT, VK_F19);
        let with_norepeat = binding(MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_F19);

        assert!(matches!(
            reg.apply_set(0, Some(plain)),
            Event::Registered(0, Some(b)) if b == plain
        ));
        assert!(matches!(
            reg.apply_set(0, Some(with_norepeat)),
            Event::Registered(0, Some(b)) if b == with_norepeat
        ));
        assert_eq!(reg.backend.ops.len(), 1);
        assert_eq!(reg.slot_for_id(1), Some(0));
    }

    #[test]
    fn registry_unregister_and_cleanup_invalidate_ids() {
        let mut reg = Registry::new(FakeBackend::default());
        let prev = binding(MOD_CONTROL | MOD_ALT, VK_F19);
        let next = binding(MOD_CONTROL | MOD_ALT, VK_F20);

        reg.apply_set(0, Some(prev));
        reg.apply_set(1, Some(next));

        assert!(matches!(reg.apply_set(0, None), Event::Registered(0, None)));
        assert_eq!(reg.slot_for_id(1), None);
        assert_eq!(reg.slot_for_id(2), Some(1));

        reg.unregister_all();
        assert!(reg.backend.active_by_id.is_empty());
        assert_eq!(reg.slot_for_id(2), None);
    }

    #[test]
    fn registry_rejects_invalid_vk_and_out_of_range_slot() {
        let mut reg = Registry::new(FakeBackend::default());
        let valid = binding(MOD_CONTROL | MOD_ALT, VK_F19);
        reg.apply_set(0, Some(valid));

        match reg.apply_set(
            0,
            Some(Binding {
                modifiers: MOD_CONTROL,
                vk: 0,
            }),
        ) {
            Event::Failed(0, code) => assert_eq!(code, ERROR_INVALID_PARAMETER),
            _ => panic!("expected Failed for vk == 0"),
        }
        assert_eq!(reg.slot_for_id(1), Some(0));

        match reg.apply_set(SLOT_COUNT, Some(valid)) {
            Event::Failed(slot, code) => {
                assert_eq!(slot, SLOT_COUNT);
                assert_eq!(code, ERROR_INVALID_PARAMETER);
            }
            _ => panic!("expected Failed for out-of-range slot"),
        }
    }

    #[test]
    fn registry_id_wraparound_skips_active_ids() {
        let mut reg = Registry::new(FakeBackend::default());
        reg.apply_set(0, Some(binding(MOD_CONTROL | MOD_ALT, VK_F19)));
        reg.next_id = MAX_HOTKEY_ID;

        reg.apply_set(1, Some(binding(MOD_CONTROL | MOD_ALT, VK_F20)));
        assert_eq!(reg.slots[1].expect("slot 1 active").id, MAX_HOTKEY_ID);

        // Next wraparound would hit FIRST_HOTKEY_ID (1), which slot 0 holds,
        // so allocation must skip to 2.
        reg.apply_set(1, Some(binding(MOD_CONTROL | MOD_ALT, VK_F21)));
        assert_eq!(reg.slots[1].expect("slot 1 active").id, FIRST_HOTKEY_ID + 1);
    }

    struct TestListener {
        listener: Listener,
        wake_rx: Receiver<()>,
        wake_count: Arc<AtomicUsize>,
    }

    impl TestListener {
        fn start() -> Self {
            let (wake_tx, wake_rx) = mpsc::channel();
            let wake_count = Arc::new(AtomicUsize::new(0));
            let wake = {
                let wake_count = Arc::clone(&wake_count);
                move || {
                    wake_count.fetch_add(1, Ordering::SeqCst);
                    let _ = wake_tx.send(());
                }
            };
            let listener = Listener::start(wake).expect("hotkey listener should start");
            Self {
                listener,
                wake_rx,
                wake_count,
            }
        }

        fn recv_event(&self) -> Event {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(event) = self.listener.try_recv() {
                    return event;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(!remaining.is_zero(), "timed out waiting for hotkey event");
                let _ = self.wake_rx.recv_timeout(remaining);
            }
        }

        fn register_unused(&self, slot: usize, candidates: &[u16]) -> Binding {
            for &vk in candidates {
                let candidate = binding(MOD_CONTROL | MOD_ALT | MOD_SHIFT, vk);
                assert!(self.listener.set(slot, Some(candidate)));
                match self.recv_event() {
                    Event::Registered(s, Some(b)) if s == slot && b == candidate => {
                        return candidate;
                    }
                    Event::Failed(s, code)
                        if s == slot && code == ERROR_HOTKEY_ALREADY_REGISTERED =>
                    {
                        continue;
                    }
                    _ => panic!("unexpected event while probing candidate vk {vk}"),
                }
            }
            panic!("all test hotkey candidates {candidates:?} are already registered on this host");
        }
    }

    #[test]
    fn win32_register_conflict_preserve_unregister_and_drop() {
        let _lock = WIN32_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let candidates = [VK_F19, VK_F20, VK_F21, VK_F22, VK_F23, VK_F24];

        let primary = TestListener::start();
        let secondary = TestListener::start();

        assert!(
            !primary
                .listener
                .set(SLOT_COUNT, Some(binding(MOD_CONTROL, VK_F19))),
            "out-of-range slot must not be queued"
        );

        let b0 = primary.register_unused(0, &candidates);
        let b1 = primary.register_unused(1, &candidates);
        assert_ne!(b0, b1);
        assert!(
            primary.wake_count.load(Ordering::SeqCst) >= 2,
            "wake callback must fire on registration events"
        );

        // Cross-listener conflict must report ERROR_HOTKEY_ALREADY_REGISTERED and wake.
        let wakes_before = secondary.wake_count.load(Ordering::SeqCst);
        assert!(secondary.listener.set(0, Some(b0)));
        match secondary.recv_event() {
            Event::Failed(0, code) => assert_eq!(code, ERROR_HOTKEY_ALREADY_REGISTERED),
            _ => panic!("expected Failed on cross-listener conflict"),
        }
        assert!(secondary.wake_count.load(Ordering::SeqCst) > wakes_before);

        // Replacing slot 0 with slot 1's binding fails and must keep `b0` registered.
        assert!(primary.listener.set(0, Some(b1)));
        match primary.recv_event() {
            Event::Failed(0, code) => assert_eq!(code, ERROR_HOTKEY_ALREADY_REGISTERED),
            _ => panic!("expected Failed when replacing slot 0 with slot 1's binding"),
        }
        assert!(secondary.listener.set(0, Some(b0)));
        match secondary.recv_event() {
            Event::Failed(0, code) => assert_eq!(code, ERROR_HOTKEY_ALREADY_REGISTERED),
            _ => panic!("old binding b0 must still be registered in Win32"),
        }

        // Unregistering slot 0 frees `b0` for another listener.
        assert!(primary.listener.set(0, None));
        assert!(matches!(primary.recv_event(), Event::Registered(0, None)));
        assert!(secondary.listener.set(0, Some(b0)));
        assert!(matches!(
            secondary.recv_event(),
            Event::Registered(0, Some(b)) if b == b0
        ));

        // Dropping `secondary` cleanly shuts down its thread and releases `b0`.
        drop(secondary);
        assert!(primary.listener.set(0, Some(b0)));
        assert!(matches!(
            primary.recv_event(),
            Event::Registered(0, Some(b)) if b == b0
        ));
    }

    #[test]
    fn win32_press_wakes_and_stale_wm_hotkey_is_ignored_after_rebind() {
        let _lock = WIN32_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let candidates = [VK_F19, VK_F20, VK_F21, VK_F22, VK_F23, VK_F24];

        let harness = TestListener::start();
        let b0 = harness.register_unused(0, &candidates);

        // Locate a second unused binding on slot 1, then release it so we know
        // `b1` is free for rebinding slot 0.
        let b1 = harness.register_unused(1, &candidates);
        assert!(harness.listener.set(1, None));
        assert!(matches!(harness.recv_event(), Event::Registered(1, None)));

        // Rebind slot 0 cleanly via a fresh listener so slot 0's first active ID
        // is deterministically `FIRST_HOTKEY_ID`.
        drop(harness);
        let harness = TestListener::start();
        assert!(harness.listener.set(0, Some(b0)));
        assert!(matches!(
            harness.recv_event(),
            Event::Registered(0, Some(b)) if b == b0
        ));

        let wakes_before = harness.wake_count.load(Ordering::SeqCst);
        let first_id = usize::try_from(FIRST_HOTKEY_ID).expect("FIRST_HOTKEY_ID is positive");
        // SAFETY: Posting WM_HOTKEY to our own live worker thread simulates
        // Windows delivering the active registration ID.
        let posted =
            unsafe { PostThreadMessageW(harness.listener.thread_id, WM_HOTKEY, first_id, 0) };
        assert_ne!(posted, 0, "PostThreadMessageW(WM_HOTKEY) should succeed");
        assert!(matches!(harness.recv_event(), Event::Pressed(0)));
        assert!(
            harness.wake_count.load(Ordering::SeqCst) > wakes_before,
            "wake callback must fire on WM_HOTKEY press"
        );

        // Rebind slot 0 from `b0` (id 1) to `b1` (id 2).
        assert!(harness.listener.set(0, Some(b1)));
        assert!(matches!(
            harness.recv_event(),
            Event::Registered(0, Some(b)) if b == b1
        ));

        // Post a stale WM_HOTKEY carrying `first_id` followed by an unregister;
        // the stale press must be ignored so the next event is `Registered(0, None)`.
        // SAFETY: Worker thread is live while `harness` holds `Listener`.
        let posted_stale =
            unsafe { PostThreadMessageW(harness.listener.thread_id, WM_HOTKEY, first_id, 0) };
        assert_ne!(posted_stale, 0);
        assert!(harness.listener.set(0, None));
        assert!(
            matches!(harness.recv_event(), Event::Registered(0, None)),
            "stale WM_HOTKEY from previous registration must not emit Pressed"
        );
    }
}
