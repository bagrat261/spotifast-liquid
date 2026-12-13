#!/usr/bin/env python3
"""
Reproducible Windows benchmark suite for Spotifast Phase 0.3.

Compares:
  1. Original Spotifast v0.18.0 baseline (unmodified)
  2. Phase 0.2 (0 ext and 10 compatible extensions)
  3. Phase 0.3 without Advanced Lyrics (0 ext and 10 compatible extensions)
  4. Phase 0.3 with Native Advanced Lyrics (60 FPS, 240 FPS, and Low-Power 30 FPS)
  5. Phase 0.3 with Liquid Glass Dark & Light enabled vs disabled
  6. Phase 0.3 Minimized playback (Win32 ShowWindow SW_MINIMIZE + IsIconic check)
  7. Phase 0.3 with 10 compatible extensions + Native Advanced Lyrics (60 FPS) + 45s soak

Metrics per scenario (median & p95 over repeated samples):
  - Binary size (bytes / MiB)
  - Cold startup latency (5 independent trials)
  - Process Working Set & Private Bytes + Process-Tree Working Set & Private Bytes
  - CPU (% of total logical CPU capacity via GetProcessTimes)
  - Strict per-PID GPU Utilization (%) and per-PID Dedicated/Shared VRAM (MiB) via Windows PDH
    (returns null when PDH counters are unavailable in sandbox; NEVER reports system-wide GPU)
  - Real UI frame times (median ms, p95 ms, effective FPS) via --bench-frame-times
  - Long-running memory growth (45s soak test)

Distinctly labels offline --demo playback vs authenticated live Spotify playback.
Never touches host %APPDATA%\\Spotify or %LOCALAPPDATA%\\spicetify.
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wintypes
import json
import math
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

# Reuse core Win32 primitives from tools/benchmark_spotifast.py
sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark_spotifast as base  # noqa: E402

user32 = ctypes.windll.user32
SW_MINIMIZE = 6
WM_CLOSE = 0x0010

COMPAT_10_RELATIVE_PATHS = [
    "cli/Extensions/autoSkipExplicit.js",
    "cli/Extensions/autoSkipVideo.js",
    "cli/Extensions/trashbin.js",
    "community/daksh2k-spicetify-stuff/Extensions/playNext.js",
    "community/daksh2k-spicetify-stuff/Extensions/volumePercentage.js",
    "community/theblockbuster1-spicetify-extensions/QueueTime/queueTime.js",
    "community/rxri-spicetify-extensions/writeify/writeify.js",
    "community/rxri-spicetify-extensions/formatColors/formatColors.js",
    "community/tetrax10-spicetify-extensions/Seek-Song/seekSong.js",
    "community/tetrax10-spicetify-extensions/Skip-or-Play-Liked-Songs/skipOrPlayLikedSongs.js",
]


def find_main_hwnd(pid: int) -> int | None:
    found_hwnd: int | None = None

    def callback(hwnd, _lparam):
        nonlocal found_hwnd
        if not user32.IsWindowVisible(hwnd):
            return True
        proc_pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_pid))
        if proc_pid.value == pid and user32.GetWindowTextLengthW(hwnd) > 0:
            found_hwnd = hwnd
            return False
        return True

    user32.EnumWindows(base.WNDENUMPROC(callback), 0)
    return found_hwnd


def graceful_close_or_terminate(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    hwnd = find_main_hwnd(proc.pid)
    if hwnd:
        user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
        try:
            proc.wait(timeout=3.0)
            return
        except subprocess.TimeoutExpired:
            pass
    base.terminate_process(proc)


def query_per_pid_gpu_and_vram(pid: int) -> dict:
    """
    Queries strict per-PID Windows PDH GPU Engine and GPU Process Memory counters.
    Never falls back to system-wide metrics.
    """
    ps_cmd = (
        f"$out = @{{ util = $null; ded_mib = $null; shr_mib = $null; src = 'per-pid-pdh-unavailable' }}; "
        f"$c1 = Get-Counter '\\GPU Engine(*pid_{pid}*)\\Utilization Percentage' -ErrorAction SilentlyContinue; "
        f"if ($c1) {{ $out.util = [double](($c1.CounterSamples | Measure-Object -Property CookedValue -Sum).Sum); $out.src = 'windows-pdh-per-pid' }}; "
        f"$c2 = Get-Counter '\\GPU Process Memory(*pid_{pid}*)\\Dedicated Usage' -ErrorAction SilentlyContinue; "
        f"if ($c2) {{ $out.ded_mib = [double](($c2.CounterSamples | Measure-Object -Property CookedValue -Sum).Sum) / 1MB }}; "
        f"$c3 = Get-Counter '\\GPU Process Memory(*pid_{pid}*)\\Shared Usage' -ErrorAction SilentlyContinue; "
        f"if ($c3) {{ $out.shr_mib = [double](($c3.CounterSamples | Measure-Object -Property CookedValue -Sum).Sum) / 1MB }}; "
        f"$out | ConvertTo-Json -Compress"
    )
    try:
        res = subprocess.run(
            ["powershell", "-NoProfile", "-Command", ps_cmd],
            capture_output=True,
            text=True,
            timeout=4,
        )
        raw = res.stdout.strip()
        if raw.startswith("{"):
            return json.loads(raw)
    except Exception:
        pass
    return {"util": None, "ded_mib": None, "shr_mib": None, "src": "per-pid-pdh-unavailable"}


def stage_extensions_dir(ref_root: Path, dst_dir: Path) -> list[str]:
    dst_dir.mkdir(parents=True, exist_ok=True)
    staged: list[str] = []
    for rel in COMPAT_10_RELATIVE_PATHS:
        src = ref_root / rel
        if src.is_file():
            shutil.copy2(src, dst_dir / src.name)
            staged.append(src.name)
        else:
            # Fallback search by filename inside ref_root
            name = Path(rel).name
            matches = list(ref_root.rglob(name))
            if matches:
                shutil.copy2(matches[0], dst_dir / name)
                staged.append(name)
            else:
                raise FileNotFoundError(f"Benchmark extension not found: {rel} under {ref_root}")
    return staged


def measure_workload(
    exe: Path,
    demo_show: str,
    extra_args: list[str],
    *,
    settle_s: float = 4.0,
    duration_s: int = 10,
    record_frame_times: bool = False,
    minimize_after_start: bool = False,
) -> dict:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-p03-bench-"))
    logical_cpus = os.cpu_count() or 1
    ft_path = tmp_dir / "frame_times.json"
    run_args = list(extra_args)
    if record_frame_times:
        run_args.extend(["--bench-frame-times", str(ft_path)])

    try:
        sec_origin = base.get_secondary_monitor_origin()
        si = base.build_secondary_startupinfo(sec_origin)
        cmd = base.build_command(exe, tmp_dir / "data", demo_show, run_args)
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            startupinfo=si,
        )
        try:
            deadline = time.perf_counter() + 18.0
            hwnd = None
            moved = False
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Spotifast exited early with code {proc.returncode}")
                if not moved and sec_origin is not None:
                    moved = base.move_pid_windows_to_secondary(proc.pid, sec_origin)
                hwnd = find_main_hwnd(proc.pid)
                if hwnd is not None:
                    if sec_origin is not None:
                        base.move_pid_windows_to_secondary(proc.pid, sec_origin)
                    break
                time.sleep(0.02)
            if hwnd is None:
                raise TimeoutError(f"Window did not appear within 18s for PID {proc.pid}")

            time.sleep(2.0)
            minimized_verified = False
            if minimize_after_start:
                user32.ShowWindow(hwnd, SW_MINIMIZE)
                time.sleep(1.0)
                minimized_verified = bool(user32.IsIconic(hwnd))
                # Delete any pre-minimize frame-time flush so post-minimize frames are cleanly isolated
                if ft_path.exists():
                    try:
                        ft_path.unlink()
                    except OSError:
                        pass

            time.sleep(max(settle_s - 2.0, 1.5))

            ws_samples: list[float] = []
            priv_samples: list[float] = []
            tree_ws_samples: list[float] = []
            tree_priv_samples: list[float] = []
            cpu_samples: list[float] = []
            gpu_util_samples: list[float] = []
            vram_ded_samples: list[float] = []
            vram_shr_samples: list[float] = []
            gpu_source = "per-pid-pdh-unavailable"
            max_proc_count = 1

            _, _, prev_cpu, _, _, _ = base.query_process_tree_stats(proc.pid)
            prev_t = time.perf_counter()

            for i in range(duration_s):
                time.sleep(1.0)
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited during sampling: {proc.returncode}")
                now_t = time.perf_counter()
                ws, priv, cpu, tree_ws, tree_priv, pcount = base.query_process_tree_stats(proc.pid)
                dt = max(now_t - prev_t, 1e-6)
                cpu_pct = max(((cpu - prev_cpu) / dt) * 100.0 / logical_cpus, 0.0)
                ws_samples.append(ws)
                priv_samples.append(priv)
                tree_ws_samples.append(tree_ws)
                tree_priv_samples.append(tree_priv)
                cpu_samples.append(cpu_pct)
                max_proc_count = max(max_proc_count, pcount)
                prev_cpu = cpu
                prev_t = now_t

                if i in (2, 7):
                    g = query_per_pid_gpu_and_vram(proc.pid)
                    gpu_source = g.get("src", "per-pid-pdh-unavailable")
                    if g.get("util") is not None:
                        gpu_util_samples.append(float(g["util"]))
                    if g.get("ded_mib") is not None:
                        vram_ded_samples.append(float(g["ded_mib"]))
                    if g.get("shr_mib") is not None:
                        vram_shr_samples.append(float(g["shr_mib"]))

            graceful_close_or_terminate(proc)

            frame_times = None
            if record_frame_times and ft_path.is_file():
                try:
                    frame_times = json.loads(ft_path.read_text(encoding="utf-8"))
                except Exception:
                    frame_times = None
            elif record_frame_times and minimize_after_start:
                frame_times = {
                    "note": "No post-minimize 60-frame flush occurred during 10s minimized window (consistent with paused animation loop).",
                    "samples": 0,
                }

            return {
                "demo_show": demo_show,
                "extra_args": extra_args,
                "minimized_requested": minimize_after_start,
                "minimized_verified_is_iconic": minimized_verified if minimize_after_start else None,
                "workload_note": "Demo mode (offline simulated playback; NOT authenticated live Spotify streaming)",
                "sample_count": len(ws_samples),
                "process_tree_max_count": max_proc_count,
                "working_set_mib": base.summarize(ws_samples, 2),
                "private_bytes_mib": base.summarize(priv_samples, 2),
                "process_tree_working_set_mib": base.summarize(tree_ws_samples, 2),
                "process_tree_private_bytes_mib": base.summarize(tree_priv_samples, 2),
                "cpu_percent_total_system": base.summarize(cpu_samples, 3),
                "gpu_per_pid_percent": {
                    "source": gpu_source,
                    **base.summarize(gpu_util_samples, 3),
                },
                "vram_per_pid_dedicated_mib": {
                    "source": gpu_source,
                    **base.summarize(vram_ded_samples, 2),
                },
                "vram_per_pid_shared_mib": {
                    "source": gpu_source,
                    **base.summarize(vram_shr_samples, 2),
                },
                "frame_times": frame_times,
            }
        finally:
            base.terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def measure_soak_workload(
    exe: Path,
    demo_show: str,
    extra_args: list[str],
    soak_s: int = 45,
) -> dict:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-p03-soak-"))
    logical_cpus = os.cpu_count() or 1
    try:
        sec_origin = base.get_secondary_monitor_origin()
        si = base.build_secondary_startupinfo(sec_origin)
        cmd = base.build_command(exe, tmp_dir / "data", demo_show, extra_args)
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            startupinfo=si,
        )
        try:
            deadline = time.perf_counter() + 18.0
            moved = False
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Soak process exited early: {proc.returncode}")
                if not moved and sec_origin is not None:
                    moved = base.move_pid_windows_to_secondary(proc.pid, sec_origin)
                if find_main_hwnd(proc.pid) is not None:
                    if sec_origin is not None:
                        base.move_pid_windows_to_secondary(proc.pid, sec_origin)
                    break
                time.sleep(0.02)

            time.sleep(4.0)
            ws_samples: list[float] = []
            priv_samples: list[float] = []
            tree_ws_samples: list[float] = []
            cpu_samples: list[float] = []

            _, _, prev_cpu, _, _, _ = base.query_process_tree_stats(proc.pid)
            prev_t = time.perf_counter()

            for _ in range(soak_s):
                time.sleep(1.0)
                if proc.poll() is not None:
                    raise RuntimeError(f"Soak process exited during run: {proc.returncode}")
                now_t = time.perf_counter()
                ws, priv, cpu, tree_ws, _, _ = base.query_process_tree_stats(proc.pid)
                dt = max(now_t - prev_t, 1e-6)
                cpu_samples.append(max(((cpu - prev_cpu) / dt) * 100.0 / logical_cpus, 0.0))
                ws_samples.append(ws)
                priv_samples.append(priv)
                tree_ws_samples.append(tree_ws)
                prev_cpu = cpu
                prev_t = now_t

            graceful_close_or_terminate(proc)
            return {
                "demo_show": demo_show,
                "duration_seconds": soak_s,
                "working_set_start_mib": round(ws_samples[0], 2),
                "working_set_end_mib": round(ws_samples[-1], 2),
                "working_set_delta_mib": round(ws_samples[-1] - ws_samples[0], 2),
                "working_set_mib": base.summarize(ws_samples, 2),
                "process_tree_working_set_mib": base.summarize(tree_ws_samples, 2),
                "private_bytes_start_mib": round(priv_samples[0], 2),
                "private_bytes_end_mib": round(priv_samples[-1], 2),
                "private_bytes_delta_mib": round(priv_samples[-1] - priv_samples[0], 2),
                "private_bytes_mib": base.summarize(priv_samples, 2),
                "cpu_percent_total_system": base.summarize(cpu_samples, 3),
            }
        finally:
            base.terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Run full Phase 0.3 benchmark suite")
    parser.add_argument(
        "--baseline-exe",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\baseline-bin\spotifast-baseline-demo.exe"),
    )
    parser.add_argument(
        "--phase02-exe",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\baseline-bin\spotifast-phase-0.2-demo.exe"),
    )
    parser.add_argument(
        "--phase03-exe",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe"),
    )
    parser.add_argument(
        "--ref-dir",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spicetify-reference"),
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spotifast\docs\benchmarks\phase_0_3_benchmarks.json"),
    )
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--duration", type=int, default=10)
    parser.add_argument("--soak-seconds", type=int, default=45)
    args = parser.parse_args()

    for label, p in [
        ("baseline", args.baseline_exe),
        ("phase02", args.phase02_exe),
        ("phase03", args.phase03_exe),
    ]:
        if not p.is_file():
            print(f"Missing {label} binary: {p}", file=sys.stderr)
            return 2

    staging_root = Path(tempfile.mkdtemp(prefix="spotifast-p03-ext-staging-"))
    ext0_dir = staging_root / "ext-0"
    ext0_dir.mkdir(parents=True, exist_ok=True)
    ext10_dir = staging_root / "ext-10-compat"

    try:
        staged_names = stage_extensions_dir(args.ref_dir, ext10_dir)
        print(f"Staged 10 unmodified compatible extensions: {staged_names}")

        results: dict = {
            "generated_utc": datetime.now(timezone.utc).isoformat(),
            "host": {
                "os": platform.platform(),
                "machine": platform.machine(),
                "logical_cpus": os.cpu_count(),
            },
            "binaries": {
                "original_spotifast_v0_18_0": {
                    "path": str(args.baseline_exe),
                    "size_bytes": args.baseline_exe.stat().st_size,
                    "size_mib": round(args.baseline_exe.stat().st_size / (1024 * 1024), 2),
                },
                "phase_0_2_final": {
                    "path": str(args.phase02_exe),
                    "size_bytes": args.phase02_exe.stat().st_size,
                    "size_mib": round(args.phase02_exe.stat().st_size / (1024 * 1024), 2),
                },
                "phase_0_3_release": {
                    "path": str(args.phase03_exe),
                    "size_bytes": args.phase03_exe.stat().st_size,
                    "size_mib": round(args.phase03_exe.stat().st_size / (1024 * 1024), 2),
                },
            },
            "extensions_10_compat": staged_names,
            "methodology": {
                "workload_distinction": (
                    "All Spotifast benchmarks execute in offline --demo mode (simulated playback, "
                    "offline TTML/demo tracks, isolated temporary --demo-data). Distinct from live "
                    "authenticated Spotify CDN audio streaming and Spotify Connect sessions."
                ),
                "gpu_and_vram_policy": (
                    "Strict per-PID Windows PDH GPU Engine and GPU Process Memory counters only; "
                    "null when unavailable inside the isolated sandbox. Never substitutes system-wide GPU."
                ),
                "optional_webview": (
                    "Not implemented / disabled by design in Phase 0.3 (zero persistent browser process; "
                    "see docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md)."
                ),
                "official_spotify_liquid_lyrics_liquify": (
                    "Not measured: host %APPDATA%\\Spotify and %LOCALAPPDATA%\\spicetify are never accessed "
                    "or modified per safety constraints; no numbers fabricated."
                ),
            },
            "scenarios": {},
        }

        def record(key: str, label: str, data: dict) -> None:
            data["label"] = label
            results["scenarios"][key] = data
            ws = data.get("working_set_mib", {}).get("median") or data.get("idle", {}).get("working_set_mib", {}).get("median")
            cpu = data.get("cpu_percent_total_system", {}).get("median") or data.get("idle", {}).get("cpu_percent_total_system", {}).get("median")
            ft = data.get("frame_times")
            ft_str = ""
            if isinstance(ft, dict) and ft.get("effective_fps_median"):
                ft_str = f" | Frame={ft['median_frame_ms']} ms (p95 {ft['p95_frame_ms']} ms, ~{ft['effective_fps_median']} FPS)"
            print(f"  -> [{key}] WS={ws} MiB | CPU={cpu}%{ft_str}")

        # 1. Original Spotifast v0.18.0
        print("\n[1/11] Original Spotifast v0.18.0 baseline...")
        record(
            "original_spotifast_v0_18_0",
            "Original Spotifast v0.18.0 (unmodified baseline)",
            {
                "startup": base.measure_startup(args.baseline_exe, [], trials=args.trials),
                "idle": measure_workload(args.baseline_exe, "playing-next", [], duration_s=args.duration),
                "playback_demo": measure_workload(args.baseline_exe, "player-bar-spectrum", [], duration_s=args.duration),
            },
        )

        # 2. Phase 0.2 (0 ext & 10 ext)
        print("\n[2/11] Phase 0.2 (0 extensions)...")
        record(
            "phase_0_2_0_ext",
            "Phase 0.2 — 0 extensions",
            {
                "startup": base.measure_startup(args.phase02_exe, ["--extensions-dir", str(ext0_dir)], trials=args.trials),
                "idle": measure_workload(args.phase02_exe, "playing-next", ["--extensions-dir", str(ext0_dir)], duration_s=args.duration),
                "playback_demo": measure_workload(args.phase02_exe, "player-bar-spectrum", ["--extensions-dir", str(ext0_dir)], duration_s=args.duration),
            },
        )

        print("\n[3/11] Phase 0.2 (10 compatible extensions)...")
        record(
            "phase_0_2_10_compat",
            "Phase 0.2 — 10 compatible extensions",
            {
                "startup": base.measure_startup(args.phase02_exe, ["--extensions-dir", str(ext10_dir)], trials=args.trials),
                "idle": measure_workload(args.phase02_exe, "playing-next", ["--extensions-dir", str(ext10_dir)], duration_s=args.duration),
                "playback_demo": measure_workload(args.phase02_exe, "player-bar-spectrum", ["--extensions-dir", str(ext10_dir)], duration_s=args.duration),
            },
        )

        # 3. Phase 0.3 without Advanced Lyrics (0 ext & 10 ext)
        print("\n[4/11] Phase 0.3 without Advanced Lyrics (0 extensions, Liquid Glass OFF)...")
        record(
            "phase_0_3_no_adv_lyrics_0_ext",
            "Phase 0.3 — Standard mode (0 ext, Advanced Lyrics OFF, Liquid Glass OFF)",
            {
                "startup": base.measure_startup(args.phase03_exe, ["--extensions-dir", str(ext0_dir)], trials=args.trials),
                "idle": measure_workload(args.phase03_exe, "playing-next", ["--extensions-dir", str(ext0_dir)], duration_s=args.duration),
                "playback_demo": measure_workload(args.phase03_exe, "player-bar-spectrum", ["--extensions-dir", str(ext0_dir)], duration_s=args.duration, record_frame_times=True),
            },
        )

        print("\n[5/11] Phase 0.3 without Advanced Lyrics (10 compatible extensions, idle)...")
        record(
            "phase_0_3_no_adv_lyrics_10_ext",
            "Phase 0.3 — 10 compatible extensions (idle, Advanced Lyrics OFF)",
            {
                "startup": base.measure_startup(args.phase03_exe, ["--extensions-dir", str(ext10_dir)], trials=args.trials),
                "idle": measure_workload(args.phase03_exe, "playing-next", ["--extensions-dir", str(ext10_dir)], duration_s=args.duration),
            },
        )

        # 4. Phase 0.3 Native Advanced Lyrics (60 FPS, 240 FPS, Low-Power 30 FPS)
        print("\n[6/11] Phase 0.3 Native Advanced Lyrics — 60 FPS...")
        record(
            "phase_0_3_advanced_lyrics_60fps",
            "Phase 0.3 — Native Advanced Lyrics Fullscreen (60 FPS cap)",
            measure_workload(
                args.phase03_exe,
                "advanced-lyrics-fullscreen",
                ["--extensions-dir", str(ext0_dir), "--lyrics-fps", "60"],
                duration_s=args.duration,
                record_frame_times=True,
            ),
        )

        print("\n[7/11] Phase 0.3 Native Advanced Lyrics — 240 FPS...")
        record(
            "phase_0_3_advanced_lyrics_240fps",
            "Phase 0.3 — Native Advanced Lyrics Fullscreen (240 FPS cap)",
            measure_workload(
                args.phase03_exe,
                "advanced-lyrics-fullscreen",
                ["--extensions-dir", str(ext0_dir), "--lyrics-fps", "240"],
                duration_s=args.duration,
                record_frame_times=True,
            ),
        )

        print("\n[8/11] Phase 0.3 Native Advanced Lyrics — Low-Power (30 FPS)...")
        record(
            "phase_0_3_advanced_lyrics_low_power",
            "Phase 0.3 — Native Advanced Lyrics Fullscreen (Low-Power 30 FPS)",
            measure_workload(
                args.phase03_exe,
                "advanced-lyrics-fullscreen",
                ["--extensions-dir", str(ext0_dir), "--low-power"],
                duration_s=args.duration,
                record_frame_times=True,
            ),
        )

        # 5. Liquid Glass Dark & Light
        print("\n[9/11] Phase 0.3 Liquid Glass Theme (Dark & Light)...")
        record(
            "phase_0_3_liquid_glass_dark",
            "Phase 0.3 — Liquid Glass Theme (Dark variant, animated GPU backdrop)",
            measure_workload(
                args.phase03_exe,
                "liquid-glass-dark",
                ["--extensions-dir", str(ext0_dir)],
                duration_s=args.duration,
                record_frame_times=True,
            ),
        )
        record(
            "phase_0_3_liquid_glass_light",
            "Phase 0.3 — Liquid Glass Theme (Light variant, animated GPU backdrop)",
            measure_workload(
                args.phase03_exe,
                "liquid-glass-light",
                ["--extensions-dir", str(ext0_dir)],
                duration_s=args.duration,
                record_frame_times=True,
            ),
        )

        # 6. Minimized Playback
        print("\n[10/11] Phase 0.3 Minimized Playback (Advanced Lyrics active, window minimized)...")
        record(
            "phase_0_3_minimized_playback",
            "Phase 0.3 — Minimized Playback (Advanced Lyrics active, SW_MINIMIZE)",
            measure_workload(
                args.phase03_exe,
                "advanced-lyrics-fullscreen",
                ["--extensions-dir", str(ext0_dir), "--lyrics-fps", "60"],
                duration_s=args.duration,
                record_frame_times=True,
                minimize_after_start=True,
            ),
        )

        # 7. 10 compatible extensions + Native Advanced Lyrics + 45s soak
        print(f"\n[11/11] Phase 0.3 — 10 compatible extensions + Native Advanced Lyrics (60 FPS) + {args.soak_seconds}s soak...")
        combo = measure_workload(
            args.phase03_exe,
            "advanced-lyrics-fullscreen",
            ["--extensions-dir", str(ext10_dir), "--lyrics-fps", "60"],
            duration_s=args.duration,
            record_frame_times=True,
        )
        combo["soak"] = measure_soak_workload(
            args.phase03_exe,
            "advanced-lyrics-fullscreen",
            ["--extensions-dir", str(ext10_dir), "--lyrics-fps", "60"],
            soak_s=args.soak_seconds,
        )
        record(
            "phase_0_3_10_ext_plus_advanced_lyrics",
            "Phase 0.3 — 10 compatible extensions + Native Advanced Lyrics (60 FPS) + soak",
            combo,
        )

        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(results, indent=2), encoding="utf-8")
        print(f"\nSaved Phase 0.3 benchmark suite results to {args.output}")
        return 0
    finally:
        shutil.rmtree(staging_root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
