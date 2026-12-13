#!/usr/bin/env python3
"""
Reproducible Windows benchmark harness for Spotifast (baseline & extension scaling).

Measures:
  - Binary size (bytes / MiB)
  - Startup latency (ms) until the process creates a visible top-level Win32 window (N trials)
  - Idle resource usage (--demo --demo-show playing-next: paused demo playback)
  - Active playback resource usage (--demo --demo-show player-bar-spectrum: playing + visualizer)

All metrics are sampled from live OS process handles (Win32 GetProcessMemoryInfo,
GetProcessTimes, EnumWindows) and Windows Performance Counters (GPU Engine).
Each run uses an isolated --demo-data temporary directory so host user files
and any existing Spotify/Spicetify installation are never touched.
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

# Win32 structures and APIs
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
PROCESS_VM_READ = 0x0010


class PROCESS_MEMORY_COUNTERS_EX(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("PageFaultCount", wintypes.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
        ("PrivateUsage", ctypes.c_size_t),
    ]


class FILETIME(ctypes.Structure):
    _fields_ = [("dwLowDateTime", wintypes.DWORD), ("dwHighDateTime", wintypes.DWORD)]


kernel32 = ctypes.windll.kernel32
psapi = ctypes.windll.psapi
user32 = ctypes.windll.user32

WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)


def has_visible_window(pid: int) -> bool:
    found = False

    def callback(hwnd, _lparam):
        nonlocal found
        if not user32.IsWindowVisible(hwnd):
            return True
        proc_pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_pid))
        if proc_pid.value == pid:
            length = user32.GetWindowTextLengthW(hwnd)
            if length > 0:
                found = True
                return False
        return True

    user32.EnumWindows(WNDENUMPROC(callback), 0)
    return found


def filetime_to_seconds(ft: FILETIME) -> float:
    ticks = (ft.dwHighDateTime << 32) | ft.dwLowDateTime
    return ticks / 10_000_000.0


def query_process_stats(handle) -> tuple[float, float, float]:
    """Returns (working_set_mib, private_mib, total_cpu_seconds)."""
    pmc = PROCESS_MEMORY_COUNTERS_EX()
    pmc.cb = ctypes.sizeof(pmc)
    if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(pmc), pmc.cb):
        raise OSError("GetProcessMemoryInfo failed")
    creation = FILETIME()
    exit_ft = FILETIME()
    kernel = FILETIME()
    user = FILETIME()
    if not kernel32.GetProcessTimes(
        handle,
        ctypes.byref(creation),
        ctypes.byref(exit_ft),
        ctypes.byref(kernel),
        ctypes.byref(user),
    ):
        raise OSError("GetProcessTimes failed")
    ws_mib = pmc.WorkingSetSize / (1024.0 * 1024.0)
    priv_mib = pmc.PrivateUsage / (1024.0 * 1024.0)
    cpu_sec = filetime_to_seconds(kernel) + filetime_to_seconds(user)
    return ws_mib, priv_mib, cpu_sec


def query_gpu_utilization(pid: int) -> tuple[float | None, float | None, str]:
    """
    Queries Windows GPU utilization.
    Tries per-PID Windows PDH GPU Engine counter first; falls back to system-level
    nvidia-smi GPU utilization + VRAM MiB when PDH GPU counters are unavailable in sandbox.
    Returns (gpu_util_percent, gpu_mem_mib, source).
    """
    ps_cmd = (
        f"$c = Get-Counter '\\GPU Engine(*pid_{pid}*)\\Utilization Percentage' "
        f"-ErrorAction SilentlyContinue; "
        f"if ($c) {{ ($c.CounterSamples | Measure-Object -Property CookedValue -Sum).Sum }} "
        f"else {{ 'NA' }}"
    )
    try:
        res = subprocess.run(
            ["powershell", "-NoProfile", "-Command", ps_cmd],
            capture_output=True,
            text=True,
            timeout=3,
        )
        out = res.stdout.strip().replace(",", ".")
        if out and out != "NA":
            return float(out), None, "windows-pdh-per-pid"
    except Exception:
        pass

    try:
        res = subprocess.run(
            [
                "nvidia-smi",
                "--query-gpu=utilization.gpu,memory.used",
                "--format=csv,noheader,nounits",
            ],
            capture_output=True,
            text=True,
            timeout=3,
        )
        if res.returncode == 0 and res.stdout.strip():
            first_line = res.stdout.strip().splitlines()[0]
            parts = [p.strip() for p in first_line.split(",")]
            if len(parts) >= 2:
                return float(parts[0]), float(parts[1]), "nvidia-smi-system-gpu"
    except Exception:
        pass

    return None, None, "unavailable"


def terminate_process(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    try:
        proc.terminate()
        proc.wait(timeout=4)
    except Exception:
        try:
            proc.kill()
            proc.wait(timeout=3)
        except Exception:
            pass


def build_command(
    exe: Path,
    demo_data: Path,
    demo_show: str | None,
    extra_args: list[str],
) -> list[str]:
    cmd = [str(exe), "--demo", "--demo-data", str(demo_data)]
    if demo_show:
        cmd.extend(["--demo-show", demo_show])
    cmd.extend(extra_args)
    return cmd


def measure_startup(
    exe: Path,
    extra_args: list[str],
    trials: int,
    timeout_s: float = 15.0,
) -> dict:
    samples_ms: list[float] = []
    for _ in range(trials):
        tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-bench-start-"))
        try:
            cmd = build_command(exe, tmp_dir, "playing-next", extra_args)
            t0 = time.perf_counter()
            proc = subprocess.Popen(
                cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            )
            try:
                deadline = t0 + timeout_s
                ready = False
                while time.perf_counter() < deadline:
                    if proc.poll() is not None:
                        raise RuntimeError(
                            f"Spotifast exited prematurely with code {proc.returncode}"
                        )
                    if has_visible_window(proc.pid):
                        samples_ms.append(round((time.perf_counter() - t0) * 1000.0, 2))
                        ready = True
                        break
                    time.sleep(0.01)
                if not ready:
                    raise TimeoutError(
                        f"Window did not appear within {timeout_s}s for PID {proc.pid}"
                    )
            finally:
                terminate_process(proc)
        finally:
            shutil.rmtree(tmp_dir, ignore_errors=True)
        time.sleep(0.4)

    return {
        "trials_ms": samples_ms,
        "median_ms": round(statistics.median(samples_ms), 2),
        "min_ms": round(min(samples_ms), 2),
        "max_ms": round(max(samples_ms), 2),
    }


def measure_steady_state(
    exe: Path,
    demo_show: str,
    extra_args: list[str],
    settle_s: float = 3.0,
    duration_s: int = 10,
) -> dict:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-bench-run-"))
    logical_cpus = os.cpu_count() or 1
    try:
        cmd = build_command(exe, tmp_dir, demo_show, extra_args)
        proc = subprocess.Popen(
            cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        )
        handle = None
        try:
            # Wait for window before settling
            deadline = time.perf_counter() + 15.0
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited early: {proc.returncode}")
                if has_visible_window(proc.pid):
                    break
                time.sleep(0.05)

            handle = kernel32.OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, proc.pid
            )
            if not handle:
                raise OSError("OpenProcess failed")

            time.sleep(settle_s)

            ws_samples: list[float] = []
            priv_samples: list[float] = []
            cpu_pct_samples: list[float] = []
            gpu_pct_samples: list[float] = []
            gpu_mem_samples: list[float] = []
            gpu_source = "unavailable"

            prev_ws, prev_priv, prev_cpu = query_process_stats(handle)
            prev_t = time.perf_counter()

            for i in range(duration_s):
                time.sleep(1.0)
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited during sampling: {proc.returncode}")
                now_t = time.perf_counter()
                ws, priv, cpu = query_process_stats(handle)
                dt = max(now_t - prev_t, 1e-6)
                cpu_pct = ((cpu - prev_cpu) / dt) * 100.0 / logical_cpus
                ws_samples.append(round(ws, 2))
                priv_samples.append(round(priv, 2))
                cpu_pct_samples.append(round(max(cpu_pct, 0.0), 3))
                prev_cpu = cpu
                prev_t = now_t

                if i in (2, 5, 8):
                    gpu_util, gpu_mem, src = query_gpu_utilization(proc.pid)
                    if gpu_util is not None:
                        gpu_pct_samples.append(round(gpu_util, 3))
                        gpu_source = src
                    if gpu_mem is not None:
                        gpu_mem_samples.append(round(gpu_mem, 1))

            return {
                "demo_show": demo_show,
                "sample_count": len(ws_samples),
                "working_set_mib": {
                    "samples": ws_samples,
                    "median": round(statistics.median(ws_samples), 2),
                    "max": round(max(ws_samples), 2),
                },
                "private_bytes_mib": {
                    "samples": priv_samples,
                    "median": round(statistics.median(priv_samples), 2),
                    "max": round(max(priv_samples), 2),
                },
                "cpu_percent_total_system": {
                    "samples": cpu_pct_samples,
                    "median": round(statistics.median(cpu_pct_samples), 3),
                    "mean": round(statistics.mean(cpu_pct_samples), 3),
                    "max": round(max(cpu_pct_samples), 3),
                },
                "gpu_engine_percent": {
                    "source": gpu_source,
                    "samples": gpu_pct_samples,
                    "median": round(statistics.median(gpu_pct_samples), 3)
                    if gpu_pct_samples
                    else None,
                    "max": round(max(gpu_pct_samples), 3) if gpu_pct_samples else None,
                    "vram_used_mib_median": round(statistics.median(gpu_mem_samples), 1)
                    if gpu_mem_samples
                    else None,
                },
            }
        finally:
            if handle:
                kernel32.CloseHandle(handle)
            terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Benchmark Spotifast release binary")
    parser.add_argument("--exe", required=True, type=Path, help="Path to spotifast.exe")
    parser.add_argument("--label", required=True, help="Scenario label")
    parser.add_argument("--output", required=True, type=Path, help="JSON output file")
    parser.add_argument("--trials", type=int, default=5, help="Startup trial count")
    parser.add_argument("--duration", type=int, default=10, help="Steady-state seconds")
    parser.add_argument(
        "--extra-arg",
        action="append",
        default=[],
        help="Extra CLI arg passed to spotifast.exe (repeatable)",
    )
    args = parser.parse_args()

    exe = args.exe.resolve()
    if not exe.is_file():
        print(f"Executable not found: {exe}", file=sys.stderr)
        return 2

    bin_bytes = exe.stat().st_size
    print(f"[{args.label}] Benchmarking {exe} ({bin_bytes / (1024*1024):.2f} MiB)...")

    startup = measure_startup(exe, args.extra_arg, trials=args.trials)
    print(f"  Startup median: {startup['median_ms']} ms (trials: {startup['trials_ms']})")

    idle = measure_steady_state(
        exe, "playing-next", args.extra_arg, settle_s=3.0, duration_s=args.duration
    )
    print(
        f"  Idle (paused): WS={idle['working_set_mib']['median']} MiB, "
        f"Priv={idle['private_bytes_mib']['median']} MiB, "
        f"CPU={idle['cpu_percent_total_system']['median']}%, "
        f"GPU={idle['gpu_engine_percent']['median']}%"
    )

    playback = measure_steady_state(
        exe,
        "player-bar-spectrum",
        args.extra_arg,
        settle_s=3.0,
        duration_s=args.duration,
    )
    print(
        f"  Playback (demo spectrum): WS={playback['working_set_mib']['median']} MiB, "
        f"Priv={playback['private_bytes_mib']['median']} MiB, "
        f"CPU={playback['cpu_percent_total_system']['median']}%, "
        f"GPU={playback['gpu_engine_percent']['median']}%"
    )

    result = {
        "label": args.label,
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "host": {
            "os": platform.platform(),
            "machine": platform.machine(),
            "logical_cpus": os.cpu_count(),
        },
        "executable": str(exe),
        "binary_size_bytes": bin_bytes,
        "binary_size_mib": round(bin_bytes / (1024.0 * 1024.0), 2),
        "extra_args": args.extra_arg,
        "startup": startup,
        "idle": idle,
        "playback_demo": playback,
    }

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Saved benchmark results to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
