#!/usr/bin/env python3
"""
Reproducible Windows benchmark harness for Spotifast (Phase 0.2).

Measures:
  - Binary size (bytes / MiB)
  - Cold startup latency (ms) until the process creates a visible top-level Win32 window (median + p95)
  - Idle resource usage (--demo --demo-show playing-next: paused demo playback)
  - Active demo playback resource usage (--demo --demo-show player-bar-spectrum: playing + visualizer)
  - Total process-tree Working Set & Private Bytes (CreateToolhelp32Snapshot + GetProcessMemoryInfo)
  - Strict per-PID GPU utilization ONLY (returns null/unavailable if Windows per-PID GPU Engine PDH
    counters are inaccessible — NEVER reports system-wide GPU utilization as application-specific)
  - Optional long-running memory stability soak test (--soak-seconds N)

Each run uses an isolated --demo-data temporary directory so host user files
and any existing official Spotify/Spicetify installation are never touched.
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

# Win32 constants & structures
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
PROCESS_VM_READ = 0x0010
TH32CS_SNAPPROCESS = 0x00000002
INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value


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


class PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ProcessID", wintypes.DWORD),
        ("th32DefaultHeapID", ctypes.POINTER(ctypes.c_ulong)),
        ("th32ModuleID", wintypes.DWORD),
        ("cntThreads", wintypes.DWORD),
        ("th32ParentProcessID", wintypes.DWORD),
        ("pcPriClassBase", wintypes.LONG),
        ("dwFlags", wintypes.DWORD),
        ("szExeFile", wintypes.WCHAR * 260),
    ]


kernel32 = ctypes.windll.kernel32
psapi = ctypes.windll.psapi
user32 = ctypes.windll.user32

WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
MONITORENUMPROC = ctypes.WINFUNCTYPE(
    wintypes.BOOL,
    wintypes.HMONITOR,
    wintypes.HDC,
    ctypes.POINTER(wintypes.RECT),
    wintypes.LPARAM,
)
MONITORINFOF_PRIMARY = 0x00000001
SW_SHOWNOACTIVATE = 4
SWP_NOSIZE = 0x0001
SWP_NOZORDER = 0x0004
SWP_NOACTIVATE = 0x0010
STARTF_USESHOWWINDOW = 0x00000001
STARTF_USEPOSITION = 0x00000004


class MONITORINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("rcMonitor", wintypes.RECT),
        ("rcWork", wintypes.RECT),
        ("dwFlags", wintypes.DWORD),
    ]


def get_secondary_monitor_origin() -> tuple[int, int] | None:
    """Returns (left + 40, top + 40) of the first non-primary display monitor, if present."""
    try:
        user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass
    origin: list[tuple[int, int]] = []

    def cb(hmon, _hdc, _lprc, _lparam):
        info = MONITORINFO()
        info.cbSize = ctypes.sizeof(MONITORINFO)
        if user32.GetMonitorInfoW(hmon, ctypes.byref(info)):
            if (info.dwFlags & MONITORINFOF_PRIMARY) == 0:
                origin.append((info.rcWork.left + 40, info.rcWork.top + 40))
                return False
        return True

    user32.EnumDisplayMonitors(None, None, MONITORENUMPROC(cb), 0)
    return origin[0] if origin else None


def build_secondary_startupinfo(origin: tuple[int, int] | None) -> subprocess.STARTUPINFO:
    si = subprocess.STARTUPINFO()
    si.dwFlags |= STARTF_USESHOWWINDOW
    si.wShowWindow = SW_SHOWNOACTIVATE
    if origin is not None:
        si.dwFlags |= STARTF_USEPOSITION
        si.dwX = origin[0]
        si.dwY = origin[1]
    return si


def move_pid_windows_to_secondary(pid: int, origin: tuple[int, int] | None) -> bool:
    """Moves any top-level window of `pid` onto the secondary monitor without activating it."""
    if origin is None:
        return False
    moved = False

    def cb(hwnd, _lparam):
        nonlocal moved
        proc_pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_pid))
        if proc_pid.value == pid and user32.GetWindowTextLengthW(hwnd) > 0:
            user32.SetWindowPos(
                hwnd,
                0,
                origin[0],
                origin[1],
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            moved = True
        return True

    user32.EnumWindows(WNDENUMPROC(cb), 0)
    return moved


def percentile(values: list[float], pct: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    if len(ordered) == 1:
        return ordered[0]
    k = (len(ordered) - 1) * (pct / 100.0)
    lo = math.floor(k)
    hi = math.ceil(k)
    if lo == hi:
        return ordered[lo]
    return ordered[lo] + (ordered[hi] - ordered[lo]) * (k - lo)


def summarize(values: list[float], digits: int = 2) -> dict:
    if not values:
        return {"samples": [], "median": None, "p95": None, "min": None, "max": None}
    return {
        "samples": [round(v, digits) for v in values],
        "median": round(statistics.median(values), digits),
        "p95": round(percentile(values, 95.0), digits),
        "mean": round(statistics.mean(values), digits),
        "min": round(min(values), digits),
        "max": round(max(values), digits),
    }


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


def query_single_pid_stats(pid: int) -> tuple[float, float, float] | None:
    """Returns (working_set_mib, private_mib, total_cpu_seconds) for one PID."""
    handle = kernel32.OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid
    )
    if not handle:
        return None
    try:
        pmc = PROCESS_MEMORY_COUNTERS_EX()
        pmc.cb = ctypes.sizeof(pmc)
        if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(pmc), pmc.cb):
            return None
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
            return None
        ws_mib = pmc.WorkingSetSize / (1024.0 * 1024.0)
        priv_mib = pmc.PrivateUsage / (1024.0 * 1024.0)
        cpu_sec = filetime_to_seconds(kernel) + filetime_to_seconds(user)
        return ws_mib, priv_mib, cpu_sec
    finally:
        kernel32.CloseHandle(handle)


def collect_process_tree_pids(root_pid: int) -> list[int]:
    """Enumerates root_pid and all live descendant processes via CreateToolhelp32Snapshot."""
    snap = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if snap == INVALID_HANDLE_VALUE:
        return [root_pid]
    children_by_parent: dict[int, list[int]] = {}
    try:
        entry = PROCESSENTRY32W()
        entry.dwSize = ctypes.sizeof(entry)
        if kernel32.Process32FirstW(snap, ctypes.byref(entry)):
            while True:
                children_by_parent.setdefault(entry.th32ParentProcessID, []).append(
                    entry.th32ProcessID
                )
                if not kernel32.Process32NextW(snap, ctypes.byref(entry)):
                    break
    finally:
        kernel32.CloseHandle(snap)

    seen: set[int] = set()
    queue = [root_pid]
    ordered: list[int] = []
    while queue:
        cur = queue.pop(0)
        if cur in seen:
            continue
        seen.add(cur)
        ordered.append(cur)
        for ch in children_by_parent.get(cur, []):
            if ch not in seen:
                queue.append(ch)
    return ordered


def query_process_tree_stats(root_pid: int) -> tuple[float, float, float, float, float, int]:
    """
    Returns (root_ws_mib, root_priv_mib, root_cpu_sec, tree_ws_mib, tree_priv_mib, proc_count).
    """
    root_stats = query_single_pid_stats(root_pid)
    if root_stats is None:
        raise OSError(f"Unable to query root PID {root_pid}")
    root_ws, root_priv, root_cpu = root_stats
    pids = collect_process_tree_pids(root_pid)
    tree_ws = root_ws
    tree_priv = root_priv
    alive_count = 1
    for pid in pids:
        if pid == root_pid:
            continue
        st = query_single_pid_stats(pid)
        if st is not None:
            tree_ws += st[0]
            tree_priv += st[1]
            alive_count += 1
    return root_ws, root_priv, root_cpu, tree_ws, tree_priv, alive_count


def query_per_pid_gpu_utilization(pid: int) -> tuple[float | None, str]:
    """
    Queries Windows per-PID GPU Engine PDH counters strictly for `pid`.
    NEVER falls back to system-wide GPU utilization (e.g. nvidia-smi) so we never
    misreport system-wide GPU load as application-specific utilization.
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
            return float(out), "windows-pdh-per-pid"
    except Exception:
        pass
    return None, "per-pid-pdh-unavailable"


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
    sec_origin = get_secondary_monitor_origin()
    for _ in range(trials):
        tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-bench-start-"))
        try:
            cmd = build_command(exe, tmp_dir, "playing-next", extra_args)
            si = build_secondary_startupinfo(sec_origin)
            t0 = time.perf_counter()
            proc = subprocess.Popen(
                cmd,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                startupinfo=si,
            )
            try:
                deadline = t0 + timeout_s
                ready = False
                moved = False
                while time.perf_counter() < deadline:
                    if proc.poll() is not None:
                        raise RuntimeError(
                            f"Spotifast exited prematurely with code {proc.returncode}"
                        )
                    if not moved and sec_origin is not None:
                        moved = move_pid_windows_to_secondary(proc.pid, sec_origin)
                    if has_visible_window(proc.pid):
                        if sec_origin is not None:
                            move_pid_windows_to_secondary(proc.pid, sec_origin)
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
        time.sleep(0.35)

    return {
        "trials_ms": samples_ms,
        "median_ms": round(statistics.median(samples_ms), 2),
        "p95_ms": round(percentile(samples_ms, 95.0), 2),
        "min_ms": round(min(samples_ms), 2),
        "max_ms": round(max(samples_ms), 2),
    }


def measure_steady_state(
    exe: Path,
    demo_show: str,
    extra_args: list[str],
    settle_s: float = 4.0,
    duration_s: int = 10,
) -> dict:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-bench-run-"))
    logical_cpus = os.cpu_count() or 1
    try:
        sec_origin = get_secondary_monitor_origin()
        si = build_secondary_startupinfo(sec_origin)
        cmd = build_command(exe, tmp_dir, demo_show, extra_args)
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            startupinfo=si,
        )
        try:
            deadline = time.perf_counter() + 15.0
            moved = False
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited early: {proc.returncode}")
                if not moved and sec_origin is not None:
                    moved = move_pid_windows_to_secondary(proc.pid, sec_origin)
                if has_visible_window(proc.pid):
                    if sec_origin is not None:
                        move_pid_windows_to_secondary(proc.pid, sec_origin)
                    break
                time.sleep(0.02)

            time.sleep(settle_s)

            ws_samples: list[float] = []
            priv_samples: list[float] = []
            tree_ws_samples: list[float] = []
            tree_priv_samples: list[float] = []
            cpu_pct_samples: list[float] = []
            gpu_pct_samples: list[float] = []
            gpu_source = "per-pid-pdh-unavailable"
            max_proc_count = 1

            _, _, prev_cpu, _, _, _ = query_process_tree_stats(proc.pid)
            prev_t = time.perf_counter()

            for i in range(duration_s):
                time.sleep(1.0)
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited during sampling: {proc.returncode}")
                now_t = time.perf_counter()
                ws, priv, cpu, tree_ws, tree_priv, pcount = query_process_tree_stats(proc.pid)
                dt = max(now_t - prev_t, 1e-6)
                cpu_pct = ((cpu - prev_cpu) / dt) * 100.0 / logical_cpus
                ws_samples.append(ws)
                priv_samples.append(priv)
                tree_ws_samples.append(tree_ws)
                tree_priv_samples.append(tree_priv)
                cpu_pct_samples.append(max(cpu_pct, 0.0))
                max_proc_count = max(max_proc_count, pcount)
                prev_cpu = cpu
                prev_t = now_t

                if i in (2, 6):
                    gpu_util, src = query_per_pid_gpu_utilization(proc.pid)
                    gpu_source = src
                    if gpu_util is not None:
                        gpu_pct_samples.append(gpu_util)

            return {
                "demo_show": demo_show,
                "workload_note": "Demo mode (offline simulated playback; not authenticated Spotify audio streaming)",
                "sample_count": len(ws_samples),
                "process_tree_max_count": max_proc_count,
                "working_set_mib": summarize(ws_samples, 2),
                "private_bytes_mib": summarize(priv_samples, 2),
                "process_tree_working_set_mib": summarize(tree_ws_samples, 2),
                "process_tree_private_bytes_mib": summarize(tree_priv_samples, 2),
                "cpu_percent_total_system": summarize(cpu_pct_samples, 3),
                "gpu_per_pid_percent": {
                    "source": gpu_source,
                    **summarize(gpu_pct_samples, 3),
                },
            }
        finally:
            terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def measure_soak(
    exe: Path,
    extra_args: list[str],
    soak_s: int,
) -> dict:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-bench-soak-"))
    logical_cpus = os.cpu_count() or 1
    try:
        sec_origin = get_secondary_monitor_origin()
        si = build_secondary_startupinfo(sec_origin)
        cmd = build_command(exe, tmp_dir, "playing-next", extra_args)
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            startupinfo=si,
        )
        try:
            deadline = time.perf_counter() + 15.0
            moved = False
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited early during soak: {proc.returncode}")
                if not moved and sec_origin is not None:
                    moved = move_pid_windows_to_secondary(proc.pid, sec_origin)
                if has_visible_window(proc.pid):
                    if sec_origin is not None:
                        move_pid_windows_to_secondary(proc.pid, sec_origin)
                    break
                time.sleep(0.02)

            time.sleep(4.0)
            ws_samples: list[float] = []
            priv_samples: list[float] = []
            cpu_samples: list[float] = []
            _, _, prev_cpu, _, _, _ = query_process_tree_stats(proc.pid)
            prev_t = time.perf_counter()

            for _ in range(soak_s):
                time.sleep(1.0)
                if proc.poll() is not None:
                    raise RuntimeError(f"Process exited during soak: {proc.returncode}")
                now_t = time.perf_counter()
                ws, priv, cpu, _, _, _ = query_process_tree_stats(proc.pid)
                dt = max(now_t - prev_t, 1e-6)
                cpu_samples.append(max(((cpu - prev_cpu) / dt) * 100.0 / logical_cpus, 0.0))
                ws_samples.append(ws)
                priv_samples.append(priv)
                prev_cpu = cpu
                prev_t = now_t

            return {
                "duration_seconds": soak_s,
                "working_set_start_mib": round(ws_samples[0], 2),
                "working_set_end_mib": round(ws_samples[-1], 2),
                "working_set_delta_mib": round(ws_samples[-1] - ws_samples[0], 2),
                "working_set_mib": summarize(ws_samples, 2),
                "private_bytes_start_mib": round(priv_samples[0], 2),
                "private_bytes_end_mib": round(priv_samples[-1], 2),
                "private_bytes_delta_mib": round(priv_samples[-1] - priv_samples[0], 2),
                "private_bytes_mib": summarize(priv_samples, 2),
                "cpu_percent_total_system": summarize(cpu_samples, 3),
            }
        finally:
            terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Benchmark Spotifast release binary (Phase 0.2)")
    parser.add_argument("--exe", required=True, type=Path, help="Path to spotifast.exe")
    parser.add_argument("--label", required=True, help="Scenario label")
    parser.add_argument("--output", required=True, type=Path, help="JSON output file")
    parser.add_argument("--trials", type=int, default=5, help="Startup trial count")
    parser.add_argument("--duration", type=int, default=10, help="Steady-state seconds")
    parser.add_argument("--settle", type=float, default=4.0, help="Settle seconds before sampling")
    parser.add_argument("--soak-seconds", type=int, default=0, help="Optional long-running soak test duration")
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
    print(f"  Startup: median={startup['median_ms']} ms, p95={startup['p95_ms']} ms (trials: {startup['trials_ms']})")

    idle = measure_steady_state(
        exe, "playing-next", args.extra_arg, settle_s=args.settle, duration_s=args.duration
    )
    print(
        f"  Idle (paused): WS={idle['working_set_mib']['median']} MiB (p95 {idle['working_set_mib']['p95']}), "
        f"TreePriv={idle['process_tree_private_bytes_mib']['median']} MiB, "
        f"CPU={idle['cpu_percent_total_system']['median']}% (p95 {idle['cpu_percent_total_system']['p95']}%), "
        f"GPU(per-PID)={idle['gpu_per_pid_percent']['median']} ({idle['gpu_per_pid_percent']['source']})"
    )

    playback = measure_steady_state(
        exe,
        "player-bar-spectrum",
        args.extra_arg,
        settle_s=args.settle,
        duration_s=args.duration,
    )
    print(
        f"  Playback (demo spectrum): WS={playback['working_set_mib']['median']} MiB (p95 {playback['working_set_mib']['p95']}), "
        f"TreePriv={playback['process_tree_private_bytes_mib']['median']} MiB, "
        f"CPU={playback['cpu_percent_total_system']['median']}% (p95 {playback['cpu_percent_total_system']['p95']}%)"
    )

    soak = None
    if args.soak_seconds > 0:
        soak = measure_soak(exe, args.extra_arg, args.soak_seconds)
        print(
            f"  Soak ({args.soak_seconds}s): Priv {soak['private_bytes_start_mib']} -> {soak['private_bytes_end_mib']} MiB "
            f"(delta {soak['private_bytes_delta_mib']:+.2f} MiB), CPU median={soak['cpu_percent_total_system']['median']}%"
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
        "soak": soak,
    }

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Saved benchmark results to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
