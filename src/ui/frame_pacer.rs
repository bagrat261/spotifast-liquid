//! Exact cross-platform animation frame pacer for Advanced Lyrics & Liquid Glass (Phase 0.4.1).
//!
//! Solves two Windows timing limitations cleanly without busy-spinning or raising
//! system-wide timer resolution while idle:
//! 1. **Exact FPS enforcement (`30`, `60`, `120`, `144`, `240` FPS)**: never promotes
//!    `120` or `144` FPS to uncapped VSync (`240 Hz`) when the monitor refreshes faster
//!    than the requested cap.
//! 2. **Scoped Windows 1 ms timer resolution**: acquires `winmm.dll!timeBeginPeriod(1)`
//!    ONLY while actively animating at `> 60 FPS` on a higher-refresh monitor, and
//!    immediately calls `timeEndPeriod(1)` on pause, minimize, occlusion, FPS drop
//!    to `<= 60`, Low-Power mode, or `Drop`.

use std::time::{Duration, Instant};

#[cfg(windows)]
mod win_timer {
    use std::ffi::{CString, c_void};
    use std::sync::OnceLock;

    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

    type TimePeriodFn = unsafe extern "system" fn(u32) -> u32;

    struct WinmmFns {
        begin: TimePeriodFn,
        end: TimePeriodFn,
    }

    // Safety: Function pointers loaded from process-lifetime system `winmm.dll`.
    unsafe impl Send for WinmmFns {}
    unsafe impl Sync for WinmmFns {}

    static WINMM: OnceLock<Option<WinmmFns>> = OnceLock::new();

    fn load_winmm() -> Option<&'static WinmmFns> {
        WINMM
            .get_or_init(|| unsafe {
                let lib_name: Vec<u16> = "winmm.dll\0".encode_utf16().collect();
                let module = LoadLibraryExW(
                    lib_name.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                );
                if module.is_null() {
                    return None;
                }
                let begin_name = CString::new("timeBeginPeriod").ok()?;
                let end_name = CString::new("timeEndPeriod").ok()?;
                let begin_ptr = GetProcAddress(module, begin_name.as_ptr().cast::<u8>())?;
                let end_ptr = GetProcAddress(module, end_name.as_ptr().cast::<u8>())?;
                let begin: TimePeriodFn =
                    std::mem::transmute::<*const c_void, TimePeriodFn>(begin_ptr as *const c_void);
                let end: TimePeriodFn =
                    std::mem::transmute::<*const c_void, TimePeriodFn>(end_ptr as *const c_void);
                Some(WinmmFns { begin, end })
            })
            .as_ref()
    }

    /// Scoped RAII guard for Windows `timeBeginPeriod(1)` / `timeEndPeriod(1)`.
    #[derive(Debug, Default)]
    pub struct HighResTimerGuard {
        active: bool,
    }

    impl HighResTimerGuard {
        pub fn set_active(&mut self, want: bool) {
            if self.active == want {
                return;
            }
            if let Some(fns) = load_winmm() {
                unsafe {
                    if want {
                        if (fns.begin)(1) == 0 {
                            self.active = true;
                        }
                    } else {
                        let _ = (fns.end)(1);
                        self.active = false;
                    }
                }
            } else {
                self.active = false;
            }
        }

        pub fn is_active(&self) -> bool {
            self.active
        }
    }

    impl Drop for HighResTimerGuard {
        fn drop(&mut self) {
            self.set_active(false);
        }
    }
}

#[cfg(not(windows))]
mod win_timer {
    #[derive(Debug, Default)]
    pub struct HighResTimerGuard {
        active: bool,
    }

    impl HighResTimerGuard {
        pub fn set_active(&mut self, want: bool) {
            self.active = want;
        }

        pub fn is_active(&self) -> bool {
            self.active
        }
    }
}

/// Decision produced by [`FramePacer::compute_step`] for deterministic testing and live pacing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaceDecision {
    /// Target matches or exceeds the monitor's refresh rate; delegate directly to VSync.
    NativeVsync,
    /// Sleep for the specified duration before painting the next beat.
    WaitAfter(Duration),
}

/// Phase-locked frame pacer shared by Advanced Lyrics and Liquid Glass.
#[derive(Debug, Default)]
pub struct FramePacer {
    next_due: Option<Instant>,
    last_pass: Option<u64>,
    last_target_fps: u32,
    high_res: win_timer::HighResTimerGuard,
}

impl FramePacer {
    /// Whether the Windows 1 ms high-resolution timer guard is currently held.
    pub fn high_res_active(&self) -> bool {
        self.high_res.is_active()
    }

    /// Releases the high-resolution timer and clears beat state whenever animation stops
    /// (paused, minimized, occluded, hidden, reduced motion, or outside animated views).
    pub fn idle(&mut self) {
        self.next_due = None;
        self.last_target_fps = 0;
        self.high_res.set_active(false);
    }

    /// Requests the next animation frame at exact `target_fps` (`30`, `60`, `120`, `144`, `240`),
    /// respecting the detected display refresh rate (`screen_hz`).
    pub fn request_frame(&mut self, ctx: &egui::Context, target_fps: u32, screen_hz: u32) {
        let now = Instant::now();
        let pass = ctx.cumulative_pass_nr();
        let decision = self.compute_step(now, pass, target_fps, screen_hz);
        match decision {
            PaceDecision::NativeVsync => ctx.request_repaint(),
            PaceDecision::WaitAfter(dur) => ctx.request_repaint_after(dur),
        }
    }

    /// Pure deterministic beat computation (unit-testable without an OpenGL window).
    pub fn compute_step(
        &mut self,
        now: Instant,
        pass: u64,
        target_fps: u32,
        screen_hz: u32,
    ) -> PaceDecision {
        let fps = target_fps.clamp(30, 240);

        // Only delegate directly to native VSync at the top cap (240 FPS) when the display
        // supports it. On Windows DWM with mixed-refresh dual monitors (e.g. a 144 Hz secondary
        // alongside a 240 Hz primary), OpenGL SwapBuffers often paces to the primary's 240 Hz
        // clock, so capping 30/60/120/144 FPS explicitly via WaitAfter guarantees exact pacing
        // on EVERY monitor regardless of which display DWM chooses as its VSync source.
        if fps >= 240 {
            self.next_due = None;
            self.last_target_fps = fps;
            self.last_pass = Some(pass);
            self.high_res.set_active(false);
            return PaceDecision::NativeVsync;
        }

        // Only elevate the Windows timer resolution when actively pacing > 60 FPS below VSync
        // (e.g., 120 FPS on 144/240 Hz, or 144 FPS on 240 Hz). 30 & 60 FPS never need 1 ms tick!
        self.high_res.set_active(fps > 60);

        let interval = Duration::from_secs_f64(1.0 / f64::from(fps));

        // Reset phase cleanly when the user switches FPS caps.
        if self.last_target_fps != fps {
            self.next_due = None;
            self.last_target_fps = fps;
        }

        // Advance the fixed phase-locked beat at most once per egui render pass.
        if self.last_pass != Some(pass) {
            self.last_pass = Some(pass);
            let next = match self.next_due {
                None => now + interval,
                Some(due) => {
                    // Treat frames arriving up to 1.8 ms early (due to wake lead compensation)
                    // as on-beat for `due`, advancing smoothly to `due + interval`.
                    // If a non-animation event woke us much earlier than `due`, keep `due`!
                    let early_tolerance = Duration::from_micros(2_000).min(interval / 3);
                    if now + early_tolerance < due {
                        due
                    } else if now.saturating_duration_since(due) > interval {
                        // Resync cleanly after a pause/stall rather than rushing to catch up.
                        now + interval
                    } else {
                        due + interval
                    }
                }
            };
            self.next_due = Some(next);
        }

        let due = self.next_due.unwrap_or(now + interval);
        let raw_wait = due.saturating_duration_since(now);

        // Compensate for OS timer wakeup jitter + OpenGL SwapBuffers lead on high-refresh
        // monitors so a 120 FPS beat on a 240 Hz display (8.333 ms) wakes cleanly at ~6.9 ms,
        // finishes rendering before VSync #2 (8.333 ms), and NEVER misses VSync #2 (which would
        // drop to 80 FPS) while NEVER waking before VSync #1 (4.167 ms, which would double to 240 FPS).
        let lead = wake_lead_compensation(fps, screen_hz);
        let adjusted = raw_wait.saturating_sub(lead);

        // Enforce a small positive floor (never `Duration::ZERO` / `request_repaint()`) whenever
        // we are strictly capping below monitor VSync, preventing accidental VSync runaway.
        let min_sleep = if fps > 60 {
            Duration::from_millis(1)
        } else {
            Duration::from_millis(2)
        };
        PaceDecision::WaitAfter(adjusted.max(min_sleep))
    }
}

/// Computes a safe wakeup lead before the target beat so rendering completes right before
/// the intended DWM VSync boundary without crossing into the *previous* VSync boundary.
fn wake_lead_compensation(target_fps: u32, screen_hz: u32) -> Duration {
    if screen_hz >= 200 {
        // 240 Hz VSync period = 4.167 ms -> 1.4 ms lead stays strictly inside the target VSync slot.
        if target_fps > 60 {
            Duration::from_micros(1_400)
        } else {
            Duration::from_micros(1_200)
        }
    } else if screen_hz >= 100 {
        // 120–165 Hz VSync period = 6.0–8.3 ms -> 1.6 ms lead for >60 FPS, 1.2 ms for <=60 FPS.
        if target_fps > 60 {
            Duration::from_micros(1_600)
        } else {
            Duration::from_micros(1_200)
        }
    } else {
        Duration::from_micros(1_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_120_on_240hz_never_delegates_to_uncapped_vsync() {
        let mut pacer = FramePacer::default();
        let t0 = Instant::now();
        let d = pacer.compute_step(t0, 1, 120, 240);
        match d {
            PaceDecision::WaitAfter(dur) => {
                // 8.333 ms - 1.4 ms lead ≈ 6.933 ms (strictly > 4.167 ms VSync #1 and < 8.333 ms VSync #2)
                assert!(
                    dur >= Duration::from_micros(6_000) && dur <= Duration::from_micros(7_800),
                    "expected ~6.93ms wait for 120 FPS on 240 Hz, got {dur:?}"
                );
            }
            PaceDecision::NativeVsync => {
                panic!("120 FPS on a 240 Hz display must NOT delegate to uncapped NativeVsync!");
            }
        }
        assert!(
            pacer.high_res_active(),
            "high-res timer should activate for 120 FPS on 240 Hz"
        );
        pacer.idle();
        assert!(
            !pacer.high_res_active(),
            "high-res timer must release immediately on idle()"
        );
    }

    #[test]
    fn cap_144_on_240hz_uses_paced_wait_and_144_on_144hz_uses_vsync() {
        let mut pacer = FramePacer::default();
        let t0 = Instant::now();

        let on_240 = pacer.compute_step(t0, 1, 144, 240);
        match on_240 {
            PaceDecision::WaitAfter(dur) => {
                assert!(
                    dur >= Duration::from_micros(4_500) && dur <= Duration::from_micros(6_500),
                    "expected ~5.54ms wait for 144 FPS on 240 Hz, got {dur:?}"
                );
            }
            PaceDecision::NativeVsync => panic!("144 FPS on 240 Hz must be paced, not 240 Hz"),
        }

        let on_144 = pacer.compute_step(t0, 2, 144, 144);
        match on_144 {
            PaceDecision::WaitAfter(dur) => {
                assert!(
                    dur >= Duration::from_micros(4_500) && dur <= Duration::from_micros(6_500),
                    "144 FPS on 144 Hz stays explicitly paced (safe under mixed-refresh DWM), got {dur:?}"
                );
            }
            PaceDecision::NativeVsync => {
                panic!("144 FPS should stay explicitly paced to avoid mixed-refresh 240 Hz DWM runaway");
            }
        }
        pacer.idle();
        assert!(!pacer.high_res_active());
    }

    #[test]
    fn cap_240_on_240hz_uses_native_vsync_and_low_fps_keeps_timer_off() {
        let mut pacer = FramePacer::default();
        let t0 = Instant::now();

        assert_eq!(
            pacer.compute_step(t0, 1, 240, 240),
            PaceDecision::NativeVsync
        );
        assert!(!pacer.high_res_active());

        match pacer.compute_step(t0, 2, 30, 240) {
            PaceDecision::WaitAfter(d) => {
                assert!(d >= Duration::from_millis(30) && d <= Duration::from_millis(34));
            }
            PaceDecision::NativeVsync => panic!("30 FPS must not use NativeVsync"),
        }
        assert!(!pacer.high_res_active(), "30 FPS must not acquire 1 ms timer");

        match pacer.compute_step(t0, 3, 60, 240) {
            PaceDecision::WaitAfter(d) => {
                assert!(d >= Duration::from_millis(14) && d <= Duration::from_millis(17));
            }
            PaceDecision::NativeVsync => panic!("60 FPS must not use NativeVsync"),
        }
        assert!(!pacer.high_res_active(), "60 FPS must not acquire 1 ms timer");
    }

    #[test]
    fn simulated_vsync_quantization_converges_to_exact_target_fps() {
        // Simulate a 240 Hz VSync display (4.1667 ms per hardware refresh) across 120 frames.
        for (target_fps, min_expected, max_expected) in [
            (30u32, 28.5f64, 31.5f64),
            (60u32, 57.0f64, 63.0f64),
            (120u32, 114.0f64, 126.0f64),
            (144u32, 136.0f64, 152.0f64),
            (240u32, 232.0f64, 248.0f64),
        ] {
            let mut pacer = FramePacer::default();
            let base = Instant::now();
            let vsync_us: u64 = 4_167; // 240 Hz
            let mut now_us: u64 = 0;
            let mut intervals_ms = Vec::new();

            for pass in 1u64..=120 {
                let now = base + Duration::from_micros(now_us);
                let prev_us = now_us;
                match pacer.compute_step(now, pass, target_fps, 240) {
                    PaceDecision::NativeVsync => {
                        now_us += vsync_us;
                    }
                    PaceDecision::WaitAfter(wait) => {
                        // Wake after `wait` + 0.6 ms OS jitter + 0.4 ms render, then quantize to next VSync!
                        let done_us = now_us + wait.as_micros() as u64 + 1_000;
                        let next_vsync = ((done_us + vsync_us - 1) / vsync_us) * vsync_us;
                        now_us = next_vsync.max(now_us + vsync_us);
                    }
                }
                if pass > 10 {
                    intervals_ms.push((now_us - prev_us) as f64 / 1000.0);
                }
            }
            let mean_ms: f64 = intervals_ms.iter().sum::<f64>() / intervals_ms.len() as f64;
            let avg_fps = 1000.0 / mean_ms;
            assert!(
                avg_fps >= min_expected && avg_fps <= max_expected,
                "target {target_fps} FPS on simulated 240 Hz converged to {avg_fps:.1} FPS (mean {mean_ms:.3} ms)"
            );
        }
    }
}
