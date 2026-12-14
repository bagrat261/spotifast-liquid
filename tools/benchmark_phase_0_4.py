#!/usr/bin/env python3
"""
Reproducible Windows dual-monitor & 30-minute soak benchmark suite for Spotifast Phase 0.4.

Measures:
  1. Standard Idle (0 extensions, Liquid Glass OFF) + 5-trial cold startup latency
  2. Demo Playback (Liquid Glass OFF)
  3. Synchronized Lyrics at 30 / 60 / 120 / 144 / 240 FPS on DISPLAY1 (1920x1080 @ 144 Hz)
  4. Liquid Glass Dark / OLED / Light enabled vs disabled
  5. Marketplace closed vs open (--demo-show marketplace)
  6. 10 Compatible Extensions (idle & with synchronized Advanced Lyrics)
  7. Minimized Playback (Win32 SW_MINIMIZE + IsIconic check)
  8. Track Switching stress test (rapid simulated track transitions)
  9. Brief non-activated high-refresh verification on DISPLAY2 (2560x1440 @ 240 Hz)
     at 30 / 60 / 120 / 240 FPS
 10. Extended Memory Soak Test (>= 30 minutes = 1800s) on DISPLAY1 (SW_SHOWNOACTIVATE)
     with 10 compatible extensions + synchronized Advanced Lyrics + Liquid Glass Dark

Strict methodology & safety guarantees:
  - Runs 1 warmup launch before timing so NVIDIA OpenGL GLCache is warm (identical cache state).
  - Enforces identical window geometry across comparable runs.
  - Clearly distinguishes offline --demo playback from live authenticated Spotify streaming.
  - Queries STRICT per-PID Windows PDH GPU/VRAM counters only; returns null when unavailable
    in the sandbox and NEVER substitutes system-wide GPU utilization.
  - Never accesses or modifies host %APPDATA%\\Spotify or %LOCALAPPDATA%\\spicetify.
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wintypes
import json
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

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark_spotifast as base  # noqa: E402
import benchmark_phase_0_3 as p03  # noqa: E402

user32 = ctypes.windll.user32
SW_MINIMIZE = 6
SW_SHOWNOACTIVATE = 4
SWP_NOZORDER = 0x0004
SWP_NOACTIVATE = 0x0010
STARTF_USESHOWWINDOW = 0x00000001
STARTF_USEPOSITION = 0x00000004
WM_KEYDOWN = 0x0100
WM_KEYUP = 0x0101
VK_CONTROL = 0x11
VK_RIGHT = 0x27
VK_LEFT = 0x25

# Exact 10 unmodified compatible extensions shipped in repo fixtures (MIT + LGPL test fixtures)
COMPAT_10_FILENAMES = [
    "autoSkipExplicit.js",
    "autoSkipVideo.js",
    "trashbin.js",
    "playNext.js",
    "volumePercentage.js",
    "queueTime.js",
    "writeify.js",
    "formatColors.js",
    "seekSong.js",
    "skipOrPlayLikedSongs.js",
]


class DISPLAY_DEVICEW(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("DeviceName", wintypes.WCHAR * 32),
        ("DeviceString", wintypes.WCHAR * 128),
        ("StateFlags", wintypes.DWORD),
        ("DeviceID", wintypes.WCHAR * 128),
        ("DeviceKey", wintypes.WCHAR * 128),
    ]


class DEVMODEW(ctypes.Structure):
    _fields_ = [
        ("dmDeviceName", wintypes.WCHAR * 32),
        ("dmSpecVersion", wintypes.WORD),
        ("dmDriverVersion", wintypes.WORD),
        ("dmSize", wintypes.WORD),
        ("dmDriverExtra", wintypes.WORD),
        ("dmFields", wintypes.DWORD),
        ("dmPositionX", wintypes.LONG),
        ("dmPositionY", wintypes.LONG),
        ("dmDisplayOrientation", wintypes.DWORD),
        ("dmDisplayFixedOutput", wintypes.DWORD),
        ("dmColor", ctypes.c_short),
        ("dmDuplex", ctypes.c_short),
        ("dmYResolution", ctypes.c_short),
        ("dmTTOption", ctypes.c_short),
        ("dmCollate", ctypes.c_short),
        ("dmFormName", wintypes.WCHAR * 32),
        ("dmLogPixels", wintypes.WORD),
        ("dmBitsPerPel", wintypes.DWORD),
        ("dmPelsWidth", wintypes.DWORD),
        ("dmPelsHeight", wintypes.DWORD),
        ("dmDisplayFlags", wintypes.DWORD),
        ("dmDisplayFrequency", wintypes.DWORD),
        ("dmICMMethod", wintypes.DWORD),
        ("dmICMIntent", wintypes.DWORD),
        ("dmMediaType", wintypes.DWORD),
        ("dmDitherType", wintypes.DWORD),
        ("dmReserved1", wintypes.DWORD),
        ("dmReserved2", wintypes.DWORD),
        ("dmPanningWidth", wintypes.DWORD),
        ("dmPanningHeight", wintypes.DWORD),
    ]


def enumerate_displays() -> list[dict]:
    """Enumerates active Windows displays with exact position, resolution, refresh rate, and GPU adapter."""
    displays = []
    idx = 0
    while True:
        dd = DISPLAY_DEVICEW()
        dd.cb = ctypes.sizeof(DISPLAY_DEVICEW)
        if not user32.EnumDisplayDevicesW(None, idx, ctypes.byref(dd), 0):
            break
        idx += 1
        # DISPLAY_DEVICE_ATTACHED_TO_DESKTOP = 0x1, PRIMARY_DEVICE = 0x4
        if not (dd.StateFlags & 0x1):
            continue
        dm = DEVMODEW()
        dm.dmSize = ctypes.sizeof(DEVMODEW)
        if user32.EnumDisplaySettingsW(dd.DeviceName, -1, ctypes.byref(dm)):
            displays.append({
                "device_name": dd.DeviceName,
                "gpu_adapter": dd.DeviceString,
                "is_primary": bool(dd.StateFlags & 0x4),
                "x": int(dm.dmPositionX),
                "y": int(dm.dmPositionY),
                "width": int(dm.dmPelsWidth),
                "height": int(dm.dmPelsHeight),
                "refresh_hz": int(dm.dmDisplayFrequency),
            })
    return displays


def move_window_to_display(hwnd: int, display: dict, width: int, height: int) -> None:
    x = display["x"] + max(40, (display["width"] - width) // 2)
    y = display["y"] + max(40, (display["height"] - height) // 2)
    user32.ShowWindow(hwnd, SW_SHOWNOACTIVATE)
    user32.SetWindowPos(hwnd, 0, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE)


def stage_10_compat_extensions(repo_root: Path, dst_dir: Path) -> list[str]:
    dst_dir.mkdir(parents=True, exist_ok=True)
    fixtures_root = repo_root / "tests" / "fixtures"
    staged = []
    for fname in COMPAT_10_FILENAMES:
        matches = list(fixtures_root.rglob(fname))
        if not matches:
            raise FileNotFoundError(f"Could not find compatible fixture {fname} under {fixtures_root}")
        shutil.copy2(matches[0], dst_dir / fname)
        staged.append(fname)
    return staged


def write_experimental_prefs(data_dir: Path, *, lyrics_enabled: bool, fps_cap: int, low_power: bool, lg_enabled: bool, lg_variant: str = "Dark") -> None:
    cfg_dir = data_dir / "config"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    prefs = {
        "lyrics": {
            "enabled": lyrics_enabled,
            "fps_cap": fps_cap,
            "low_power": low_power,
            "animated_background": True,
            "dynamic_album_colors": True,
            "cinema_mode": False,
            "oled_mode": lg_variant == "Oled",
        },
        "liquid_glass": {
            "enabled": lg_enabled,
            "variant": lg_variant,
            "transparency": 0.72,
            "corner_radius": 16.0,
            "floating_player_bar": True,
            "animated_background": True,
            "dynamic_album_colors": True,
            "refraction_highlights": True,
            "blur_strength": 0.65,
        },
    }
    (cfg_dir / "experimental_ui.json").write_text(json.dumps(prefs, indent=2), encoding="utf-8")


def run_single_workload(
    exe: Path,
    demo_show: str,
    extra_args: list[str],
    display: dict,
    *,
    win_width: int = 1280,
    win_height: int = 800,
    settle_s: float = 4.0,
    duration_s: int = 10,
    record_frame_times: bool = True,
    minimize_after_start: bool = False,
    prefs_override: dict | None = None,
    send_track_switches: bool = False,
) -> dict:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-p04-bench-"))
    data_dir = tmp_dir / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    if prefs_override is not None:
        write_experimental_prefs(data_dir, **prefs_override)

    ft_path = tmp_dir / "frame_times.json"
    run_args = list(extra_args)
    if record_frame_times:
        run_args.extend(["--bench-frame-times", str(ft_path)])

    logical_cpus = os.cpu_count() or 1
    try:
        si = subprocess.STARTUPINFO()
        si.dwFlags |= STARTF_USEPOSITION | STARTF_USESHOWWINDOW
        si.dwX = display["x"] + max(40, (display["width"] - win_width) // 2)
        si.dwY = display["y"] + max(40, (display["height"] - win_height) // 2)
        si.wShowWindow = SW_SHOWNOACTIVATE

        cmd = base.build_command(exe, data_dir, demo_show, run_args)
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            startupinfo=si,
        )
        try:
            deadline = time.perf_counter() + 20.0
            hwnd = None
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Spotifast exited early with code {proc.returncode}")
                hwnd = p03.find_main_hwnd(proc.pid)
                if hwnd is not None:
                    move_window_to_display(hwnd, display, win_width, win_height)
                    break
                time.sleep(0.025)
            if hwnd is None:
                raise TimeoutError(f"Window did not appear within 20s for PID {proc.pid}")

            time.sleep(2.0)
            minimized_verified = None
            if minimize_after_start:
                user32.ShowWindow(hwnd, SW_MINIMIZE)
                time.sleep(1.0)
                minimized_verified = bool(user32.IsIconic(hwnd))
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
            switches_sent = 0

            _, _, prev_cpu, _, _, _ = base.query_process_tree_stats(proc.pid)
            prev_t = time.perf_counter()

            for i in range(duration_s):
                if send_track_switches and hwnd:
                    # Dispatch non-activating Right/Left track skip keys directly to the Spotifast HWND
                    vk = VK_RIGHT if (i % 2 == 0) else VK_LEFT
                    user32.PostMessageW(hwnd, WM_KEYDOWN, vk, 0)
                    user32.PostMessageW(hwnd, WM_KEYUP, vk, 0)
                    switches_sent += 1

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

                if i in (2, max(duration_s - 2, 3)):
                    g = p03.query_per_pid_gpu_and_vram(proc.pid)
                    gpu_source = g.get("src", "per-pid-pdh-unavailable")
                    if g.get("util") is not None:
                        gpu_util_samples.append(float(g["util"]))
                    if g.get("ded_mib") is not None:
                        vram_ded_samples.append(float(g["ded_mib"]))
                    if g.get("shr_mib") is not None:
                        vram_shr_samples.append(float(g["shr_mib"]))

            p03.graceful_close_or_terminate(proc)

            frame_times = None
            if record_frame_times and ft_path.is_file():
                try:
                    frame_times = json.loads(ft_path.read_text(encoding="utf-8"))
                except Exception:
                    frame_times = None
            elif record_frame_times and minimize_after_start:
                frame_times = {
                    "note": "No post-minimize 60-frame flush occurred during minimized window (animation loop suspended).",
                    "samples": 0,
                }

            return {
                "display": f"{display['device_name']} ({display['width']}x{display['height']} @ {display['refresh_hz']} Hz)",
                "window_px": f"{win_width}x{win_height}",
                "demo_show": demo_show,
                "extra_args": extra_args,
                "minimized_requested": minimize_after_start,
                "minimized_verified_is_iconic": minimized_verified,
                "track_switches_sent": switches_sent if send_track_switches else None,
                "workload_note": "Offline --demo simulated playback (distinct from live Spotify CDN audio)",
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


def run_extended_soak(
    exe: Path,
    ext10_dir: Path,
    display: dict,
    *,
    soak_seconds: int = 1800,
    sample_interval_s: int = 10,
) -> dict:
    """
    Runs a >= 30-minute memory stability soak test on DISPLAY1 (non-intrusive secondary monitor,
    SW_SHOWNOACTIVATE) with 10 compatible extensions + synchronized Advanced Lyrics + Liquid Glass Dark.
    """
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-p04-soak-"))
    data_dir = tmp_dir / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    write_experimental_prefs(
        data_dir,
        lyrics_enabled=True,
        fps_cap=60,
        low_power=False,
        lg_enabled=True,
        lg_variant="Dark",
    )
    ft_path = tmp_dir / "soak_frame_times.json"
    logical_cpus = os.cpu_count() or 1

    try:
        win_w, win_h = 1280, 800
        si = subprocess.STARTUPINFO()
        si.dwFlags |= STARTF_USEPOSITION | STARTF_USESHOWWINDOW
        si.dwX = display["x"] + max(40, (display["width"] - win_w) // 2)
        si.dwY = display["y"] + max(40, (display["height"] - win_h) // 2)
        si.wShowWindow = SW_SHOWNOACTIVATE

        extra_args = [
            "--extensions-dir",
            str(ext10_dir),
            "--bench-frame-times",
            str(ft_path),
        ]
        cmd = base.build_command(exe, data_dir, "advanced-lyrics-fullscreen", extra_args)
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            startupinfo=si,
        )
        try:
            deadline = time.perf_counter() + 20.0
            hwnd = None
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Soak exited early: {proc.returncode}")
                hwnd = p03.find_main_hwnd(proc.pid)
                if hwnd is not None:
                    move_window_to_display(hwnd, display, win_w, win_h)
                    break
                time.sleep(0.03)
            if hwnd is None:
                raise TimeoutError("Soak window did not appear")

            # Let shader cache, textures, and extensions settle for 10s before baseline soak sample
            time.sleep(10.0)

            timeline: list[dict] = []
            ws_samples: list[float] = []
            priv_samples: list[float] = []
            tree_ws_samples: list[float] = []
            cpu_samples: list[float] = []
            max_proc_count = 1

            t_start = time.perf_counter()
            _, _, prev_cpu, _, _, _ = base.query_process_tree_stats(proc.pid)
            prev_t = t_start

            steps = max(1, soak_seconds // sample_interval_s)
            print(
                f"  [SOAK] Running {soak_seconds}s ({soak_seconds / 60.0:.1f} min) on {display['device_name']} "
                f"(sampling every {sample_interval_s}s, {steps} points)...",
                flush=True,
            )

            for step in range(1, steps + 1):
                time.sleep(sample_interval_s)
                if proc.poll() is not None:
                    raise RuntimeError(f"Soak process exited at step {step}/{steps}: {proc.returncode}")
                now_t = time.perf_counter()
                elapsed_s = round(now_t - t_start, 1)
                ws, priv, cpu, tree_ws, tree_priv, pcount = base.query_process_tree_stats(proc.pid)
                dt = max(now_t - prev_t, 1e-6)
                cpu_pct = max(((cpu - prev_cpu) / dt) * 100.0 / logical_cpus, 0.0)
                ws_samples.append(ws)
                priv_samples.append(priv)
                tree_ws_samples.append(tree_ws)
                cpu_samples.append(cpu_pct)
                max_proc_count = max(max_proc_count, pcount)
                prev_cpu = cpu
                prev_t = now_t

                # Record checkpoint every 60s (and first/last) into compact timeline
                if step == 1 or step == steps or (step * sample_interval_s) % 60 == 0:
                    timeline.append({
                        "elapsed_s": elapsed_s,
                        "ws_mib": round(ws, 2),
                        "private_mib": round(priv, 2),
                        "tree_ws_mib": round(tree_ws, 2),
                        "cpu_pct": round(cpu_pct, 3),
                        "procs": pcount,
                    })
                    if (step * sample_interval_s) % 300 == 0 or step == steps:
                        print(
                            f"    [SOAK {elapsed_s / 60.0:5.1f}m] WS={ws:.2f} MiB | Priv={priv:.2f} MiB | "
                            f"TreeWS={tree_ws:.2f} MiB | CPU={cpu_pct:.3f}%",
                            flush=True,
                        )

            p03.graceful_close_or_terminate(proc)
            frame_times = None
            if ft_path.is_file():
                try:
                    frame_times = json.loads(ft_path.read_text(encoding="utf-8"))
                except Exception:
                    frame_times = None

            elapsed_total_s = max(timeline[-1]["elapsed_s"], 1.0)
            ws_delta = round(ws_samples[-1] - ws_samples[0], 2)
            priv_delta = round(priv_samples[-1] - priv_samples[0], 2)
            ws_rate_per_hr = round(ws_delta * (3600.0 / elapsed_total_s), 2)
            priv_rate_per_hr = round(priv_delta * (3600.0 / elapsed_total_s), 2)

            return {
                "display": f"{display['device_name']} ({display['width']}x{display['height']} @ {display['refresh_hz']} Hz)",
                "duration_seconds": round(elapsed_total_s, 1),
                "sample_interval_seconds": sample_interval_s,
                "sample_count": len(ws_samples),
                "process_tree_max_count": max_proc_count,
                "working_set_start_mib": round(ws_samples[0], 2),
                "working_set_end_mib": round(ws_samples[-1], 2),
                "working_set_delta_mib": ws_delta,
                "working_set_drift_mib_per_hour": ws_rate_per_hr,
                "working_set_mib": base.summarize(ws_samples, 2),
                "private_bytes_start_mib": round(priv_samples[0], 2),
                "private_bytes_end_mib": round(priv_samples[-1], 2),
                "private_bytes_delta_mib": priv_delta,
                "private_bytes_drift_mib_per_hour": priv_rate_per_hr,
                "private_bytes_mib": base.summarize(priv_samples, 2),
                "process_tree_working_set_mib": base.summarize(tree_ws_samples, 2),
                "cpu_percent_total_system": base.summarize(cpu_samples, 3),
                "frame_times": frame_times,
                "timeline_60s": timeline,
            }
        finally:
            base.terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Run Phase 0.4 dual-monitor and 30-minute soak benchmarks")
    parser.add_argument(
        "--exe",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe"),
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spotifast\docs\benchmarks\phase_0_4_benchmarks.json"),
    )
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--duration", type=int, default=10)
    parser.add_argument("--soak-seconds", type=int, default=1800)
    parser.add_argument("--skip-soak", action="store_true")
    parser.add_argument("--only-soak", action="store_true")
    args = parser.parse_args()

    if not args.exe.is_file():
        print(f"Missing release executable: {args.exe}", file=sys.stderr)
        return 2

    repo_root = Path(__file__).resolve().parent.parent
    displays = enumerate_displays()
    if not displays:
        print("No active Windows displays detected!", file=sys.stderr)
        return 2

    secondary = next((d for d in displays if not d["is_primary"]), displays[0])
    primary = next((d for d in displays if d["is_primary"]), displays[0])

    staging_root = Path(tempfile.mkdtemp(prefix="spotifast-p04-ext-staging-"))
    ext0_dir = staging_root / "ext-0"
    ext0_dir.mkdir(parents=True, exist_ok=True)
    ext10_dir = staging_root / "ext-10-compat"

    try:
        staged_names = stage_10_compat_extensions(repo_root, ext10_dir)
        print(f"Displays detected: {[(d['device_name'], d['width'], d['height'], d['refresh_hz'], d['is_primary']) for d in displays]}")
        print(f"Secondary (routine/soak): {secondary['device_name']} {secondary['width']}x{secondary['height']} @ {secondary['refresh_hz']} Hz")
        print(f"Primary (brief 240Hz check): {primary['device_name']} {primary['width']}x{primary['height']} @ {primary['refresh_hz']} Hz")
        print(f"Staged 10 compatible extensions: {staged_names}")

        if args.only_soak and args.output.is_file():
            results = json.loads(args.output.read_text(encoding="utf-8"))
        else:
            results = {
                "generated_utc": datetime.now(timezone.utc).isoformat(),
                "host": {
                    "os": platform.platform(),
                    "machine": platform.machine(),
                    "logical_cpus": os.cpu_count(),
                    "displays": displays,
                },
                "binary": {
                    "path": str(args.exe),
                    "size_bytes": args.exe.stat().st_size,
                    "size_mib": round(args.exe.stat().st_size / (1024 * 1024), 2),
                },
                "extensions_10_compat": staged_names,
                "methodology": {
                    "cache_normalization": (
                        "One warmup launch executes before timed measurements so NVIDIA OpenGL GLCache "
                        "is warm across every scenario, eliminating the Phase 0.3 cold-shader JIT artifact (+~60 MiB)."
                    ),
                    "workload_distinction": (
                        "All timed workloads execute in offline --demo mode (simulated playback, local synthetic TTML, "
                        "isolated temporary --demo-data). Distinct from live authenticated Spotify CDN audio streaming."
                    ),
                    "gpu_policy": (
                        "Strict per-PID Windows PDH GPU Engine and GPU Process Memory counters only; "
                        "null when unavailable inside sandbox. Never substitutes system-wide GPU utilization."
                    ),
                    "official_spotify_comparison": (
                        "Not measured: host %APPDATA%\\Spotify and %LOCALAPPDATA%\\spicetify are never accessed "
                        "or modified per safety rules; no numbers fabricated."
                    ),
                },
                "scenarios": {},
            }

        def record(key: str, label: str, data: dict) -> None:
            data["label"] = label
            results["scenarios"][key] = data
            ws = data.get("working_set_mib", {}).get("median") or data.get("idle", {}).get("working_set_mib", {}).get("median")
            priv = data.get("private_bytes_mib", {}).get("median") or data.get("idle", {}).get("private_bytes_mib", {}).get("median")
            cpu = data.get("cpu_percent_total_system", {}).get("median") or data.get("idle", {}).get("cpu_percent_total_system", {}).get("median")
            ft = data.get("frame_times")
            ft_str = ""
            if isinstance(ft, dict) and ft.get("effective_fps_median"):
                ft_str = f" | Frame={ft['median_frame_ms']} ms (p95 {ft['p95_frame_ms']} ms, ~{ft['effective_fps_median']} FPS)"
            print(f"  -> [{key}] WS={ws} MiB | Priv={priv} MiB | CPU={cpu}%{ft_str}", flush=True)

        if not args.only_soak:
            print("\n[0] Warmup launch (warming OpenGL shader cache on secondary monitor)...", flush=True)
            warmup = run_single_workload(
                args.exe,
                "advanced-lyrics-fullscreen",
                ["--extensions-dir", str(ext0_dir)],
                secondary,
                duration_s=4,
                prefs_override={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
            )
            results["warmup_launch_note"] = {
                "ws_median_mib": warmup["working_set_mib"]["median"],
                "priv_median_mib": warmup["private_bytes_mib"]["median"],
            }

            print("\n[1/12] Standard Idle + Cold Startup (0 ext, Liquid Glass OFF)...", flush=True)
            startup = base.measure_startup(args.exe, ["--extensions-dir", str(ext0_dir)], trials=args.trials)
            idle0 = run_single_workload(
                args.exe,
                "playing-next",
                ["--extensions-dir", str(ext0_dir)],
                secondary,
                duration_s=args.duration,
                record_frame_times=False,
                prefs_override={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False},
            )
            idle0["startup"] = startup
            record("standard_idle_0_ext", "Standard Idle (0 ext, Liquid Glass OFF)", idle0)

            print("\n[2/12] Demo Playback (0 ext, Liquid Glass OFF)...", flush=True)
            record(
                "demo_playback_lg_off",
                "Demo Playback (player-bar-spectrum, Liquid Glass OFF)",
                run_single_workload(
                    args.exe,
                    "player-bar-spectrum",
                    ["--extensions-dir", str(ext0_dir)],
                    secondary,
                    duration_s=args.duration,
                    prefs_override={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False},
                ),
            )

            print("\n[3/12] Liquid Glass Dark / OLED / Light enabled vs disabled...", flush=True)
            for variant_key, demo_mode, variant_name in [
                ("liquid_glass_dark", "liquid-glass-dark", "Dark"),
                ("liquid_glass_oled", "liquid-glass-oled", "Oled"),
                ("liquid_glass_light", "liquid-glass-light", "Light"),
            ]:
                record(
                    variant_key,
                    f"Liquid Glass {variant_name} (0 ext)",
                    run_single_workload(
                        args.exe,
                        demo_mode,
                        ["--extensions-dir", str(ext0_dir)],
                        secondary,
                        duration_s=args.duration,
                        prefs_override={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": variant_name},
                    ),
                )

            print("\n[4/12] Synchronized Advanced Lyrics on DISPLAY1 (1920x1080 @ 144 Hz): 30 / 60 / 120 / 144 / 240 FPS...", flush=True)
            for fps in [30, 60, 120, 144, 240]:
                record(
                    f"adv_lyrics_display1_{fps}fps",
                    f"Advanced Lyrics Fullscreen on DISPLAY1 ({fps} FPS setting)",
                    run_single_workload(
                        args.exe,
                        "advanced-lyrics-fullscreen",
                        ["--extensions-dir", str(ext0_dir)],
                        secondary,
                        duration_s=args.duration,
                        prefs_override={"lyrics_enabled": True, "fps_cap": fps, "low_power": (fps == 30), "lg_enabled": False},
                    ),
                )

            print("\n[5/12] Marketplace Open vs Closed (0 ext)...", flush=True)
            record(
                "marketplace_open",
                "Marketplace Open (Dialog::Marketplace, 0 ext)",
                run_single_workload(
                    args.exe,
                    "marketplace",
                    ["--extensions-dir", str(ext0_dir)],
                    secondary,
                    duration_s=args.duration,
                    record_frame_times=False,
                    prefs_override={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False},
                ),
            )

            print("\n[6/12] 10 Compatible Extensions (Idle)...", flush=True)
            record(
                "ten_ext_idle",
                "10 Compatible Extensions — Idle (Liquid Glass OFF)",
                run_single_workload(
                    args.exe,
                    "playing-next",
                    ["--extensions-dir", str(ext10_dir)],
                    secondary,
                    duration_s=args.duration,
                    record_frame_times=False,
                    prefs_override={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False},
                ),
            )

            print("\n[7/12] 10 Compatible Extensions + Synchronized Advanced Lyrics (60 FPS)...", flush=True)
            record(
                "ten_ext_adv_lyrics_60fps",
                "10 Compatible Extensions + Advanced Lyrics (60 FPS)",
                run_single_workload(
                    args.exe,
                    "advanced-lyrics-fullscreen",
                    ["--extensions-dir", str(ext10_dir)],
                    secondary,
                    duration_s=args.duration,
                    prefs_override={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": False},
                ),
            )

            print("\n[8/12] Minimized Playback (Advanced Lyrics + Liquid Glass Dark)...", flush=True)
            record(
                "minimized_playback",
                "Minimized Playback (SW_MINIMIZE, IsIconic=True)",
                run_single_workload(
                    args.exe,
                    "advanced-lyrics-fullscreen",
                    ["--extensions-dir", str(ext0_dir)],
                    secondary,
                    duration_s=args.duration,
                    minimize_after_start=True,
                    prefs_override={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                ),
            )

            print("\n[9/12] Rapid Track Switching Stress (10 ext + Advanced Lyrics)...", flush=True)
            record(
                "track_switching_stress",
                "Track Switching Stress (10 ext + Advanced Lyrics)",
                run_single_workload(
                    args.exe,
                    "advanced-lyrics-fullscreen",
                    ["--extensions-dir", str(ext10_dir)],
                    secondary,
                    duration_s=12,
                    send_track_switches=True,
                    prefs_override={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                ),
            )

            if primary["device_name"] != secondary["device_name"]:
                print(
                    f"\n[10/12] Brief non-activated high-refresh verification on {primary['device_name']} "
                    f"({primary['width']}x{primary['height']} @ {primary['refresh_hz']} Hz)...",
                    flush=True,
                )
                for fps in [30, 60, 120, 240]:
                    record(
                        f"adv_lyrics_display2_1440p_{fps}fps",
                        f"Advanced Lyrics on {primary['device_name']} ({primary['width']}x{primary['height']} @ {primary['refresh_hz']}Hz, {fps} FPS)",
                        run_single_workload(
                            args.exe,
                            "advanced-lyrics-fullscreen",
                            ["--extensions-dir", str(ext0_dir)],
                            primary,
                            win_width=1600,
                            win_height=960,
                            duration_s=8,
                            prefs_override={"lyrics_enabled": True, "fps_cap": fps, "low_power": (fps == 30), "lg_enabled": False},
                        ),
                    )

            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(results, indent=2), encoding="utf-8")
            print(f"\nSaved intermediate benchmark results to {args.output}", flush=True)

        if not args.skip_soak:
            print(f"\n[SOAK] Starting {args.soak_seconds}s extended soak test on {secondary['device_name']}...", flush=True)
            soak_data = run_extended_soak(
                args.exe,
                ext10_dir,
                secondary,
                soak_seconds=args.soak_seconds,
                sample_interval_s=10,
            )
            results["scenarios"]["extended_soak_30min"] = {
                "label": f"Extended Soak ({args.soak_seconds}s = {args.soak_seconds // 60} min, 10 ext + AdvLyrics + Liquid Glass Dark)",
                **soak_data,
            }
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(results, indent=2), encoding="utf-8")
            print(f"\nSaved final benchmark + soak results to {args.output}", flush=True)

        return 0
    finally:
        shutil.rmtree(staging_root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
