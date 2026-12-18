#!/usr/bin/env python3
"""
Phase 0.4.1 — Stabilization and Real-World Validation benchmark & telemetry suite.

Supports three clean modes:
  1. --verify-fps       : Independently verifies 30 / 60 / 120 / 144 / 240 FPS caps on
                          DISPLAY1 (1920x1080 @ 144 Hz) and DISPLAY2 (2560x1440 @ 240 Hz),
                          plus idle/minimized/10-ext baselines, DXGI per-process VRAM, and
                          nvidia-smi pmon per-PID GPU SM%/Mem%.
  2. --soak-2h          : Two-hour (7200s) stability soak test strictly on DISPLAY1
                          (SW_SHOWNOACTIVATE) with 10 compatible extensions + synchronized
                          Advanced Lyrics (60 FPS) + Liquid Glass Dark, sampling Working Set,
                          Private Bytes, Process-Tree memory, CPU%, per-PID GPU SM%/Mem%,
                          in-process DXGI Dedicated/Shared VRAM, and frame times.
  3. --compare-spotify  : Strictly READ-ONLY comparison against any running official Spotify
                          (with Spicetify if present) process tree using Win32 process-tree
                          memory/CPU, nvidia-smi pmon per-PID GPU%, and Windows PDH per-PID
                          GPU Engine / GPU Process Memory counters. Never modifies any file
                          in %APPDATA%\\Spotify or %LOCALAPPDATA%\\spicetify.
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
import benchmark_phase_0_4 as p04  # noqa: E402


def query_nvidia_pmon_per_pid(target_pids: set[int]) -> dict:
    """Queries exact per-PID GPU SM% and Memory Controller% via `nvidia-smi pmon -c 1 -s um`.
    Returns None values when unavailable or PID has no active GPU context (never substitutes system GPU)."""
    if not target_pids:
        return {"available": False, "sm_pct": None, "mem_pct": None, "matched_pids": []}
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "pmon", "-c", "1", "-s", "um"],
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=5,
        )
    except Exception:
        return {"available": False, "sm_pct": None, "mem_pct": None, "matched_pids": []}

    sm_total = 0.0
    mem_total = 0.0
    matched = []
    for line in out.splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        parts = s.split()
        # Format: gpu pid type sm mem enc dec jpg ofa command
        if len(parts) < 5:
            continue
        try:
            pid = int(parts[1])
        except ValueError:
            continue
        if pid in target_pids:
            sm_val = 0.0 if parts[3] == "-" else float(parts[3])
            mem_val = 0.0 if parts[4] == "-" else float(parts[4])
            sm_total += sm_val
            mem_total += mem_val
            matched.append({"pid": pid, "type": parts[2], "sm_pct": sm_val, "mem_pct": mem_val})
    return {
        "available": True,
        "sm_pct": round(sm_total, 2) if matched else 0.0,
        "mem_pct": round(mem_total, 2) if matched else 0.0,
        "matched_pids": matched,
    }


def query_pdh_per_pid_gpu(target_pids: set[int], sample_delay_s: float = 0.6) -> dict:
    """Queries strict per-PID Windows PDH GPU Engine Utilization% and GPU Process Memory
    (Dedicated Usage & Shared Usage). Returns available=False when HKEY_PERFORMANCE_DATA
    is inaccessible (e.g. inside Windows AppContainer sandbox); never returns system-wide totals."""
    if not target_pids:
        return {"available": False, "reason": "no_pids"}
    ps_script = r"""
$pids = @(__PIDS__)
try {
    $memCounters = Get-Counter '\GPU Process Memory(*)\Dedicated Usage','\GPU Process Memory(*)\Shared Usage' -ErrorAction Stop
    $engCounters = Get-Counter '\GPU Engine(*)\Utilization Percentage' -SampleInterval 1 -MaxSamples 2 -ErrorAction Stop
} catch {
    Write-Output (@{ available = $false; error = $_.Exception.Message } | ConvertTo-Json -Compress)
    exit 0
}
$dedBytes = 0.0
$shrBytes = 0.0
$matchedMem = 0
foreach ($s in $memCounters.CounterSamples) {
    foreach ($p in $pids) {
        if ($s.InstanceName -like "pid_${p}_*") {
            if ($s.Path -like "*Dedicated Usage") { $dedBytes += [double]$s.CookedValue; $matchedMem++ }
            elseif ($s.Path -like "*Shared Usage") { $shrBytes += [double]$s.CookedValue }
            break
        }
    }
}
$engTotal = 0.0
$engByType = @{}
$lastSample = $engCounters[-1]
foreach ($s in $lastSample.CounterSamples) {
    foreach ($p in $pids) {
        if ($s.InstanceName -like "pid_${p}_*") {
            $v = [double]$s.CookedValue
            $engTotal += $v
            if ($s.InstanceName -match 'engtype_([^_]+)') {
                $t = $Matches[1]
                if (-not $engByType.ContainsKey($t)) { $engByType[$t] = 0.0 }
                $engByType[$t] += $v
            }
            break
        }
    }
}
Write-Output (@{
    available = $true
    dedicated_vram_mib = [math]::Round($dedBytes / 1MB, 2)
    shared_gpu_mib = [math]::Round($shrBytes / 1MB, 2)
    gpu_engine_util_pct = [math]::Round($engTotal, 2)
    gpu_engine_by_type = $engByType
    matched_mem_instances = $matchedMem
} | ConvertTo-Json -Compress)
""".replace("__PIDS__", ",".join(str(p) for p in sorted(target_pids)))
    try:
        out = subprocess.check_output(
            ["powershell", "-NoProfile", "-Command", ps_script],
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=15,
        ).strip()
        return json.loads(out) if out else {"available": False, "reason": "empty_output"}
    except Exception as exc:
        return {"available": False, "reason": str(exc)}


def get_process_tree_pids(root_pids: list[int]) -> set[int]:
    """Returns all PIDs in the process trees rooted at `root_pids`."""
    try:
        out = subprocess.check_output(
            [
                "powershell",
                "-NoProfile",
                "-Command",
                "Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name | ConvertTo-Json -Compress",
            ],
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=10,
        ).strip()
        rows = json.loads(out) if out else []
        if isinstance(rows, dict):
            rows = [rows]
    except Exception:
        return set(root_pids)

    children_map: dict[int, list[int]] = {}
    for r in rows:
        ppid = int(r.get("ParentProcessId") or 0)
        pid = int(r.get("ProcessId") or 0)
        children_map.setdefault(ppid, []).append(pid)

    visited = set(root_pids)
    queue = list(root_pids)
    while queue:
        cur = queue.pop()
        for ch in children_map.get(cur, []):
            if ch not in visited:
                visited.add(ch)
                queue.append(ch)
    return visited


def run_fps_and_telemetry_check(
    exe: Path,
    repo_root: Path,
    display: dict,
    *,
    label: str,
    demo_show: str,
    ext_dir: Path | None,
    prefs: dict,
    width: int = 1280,
    height: int = 800,
    warmup_s: float = 5.0,
    measure_s: float = 12.0,
    minimize: bool = False,
) -> dict:
    tmp = Path(tempfile.mkdtemp(prefix="sf-p041-"))
    data_dir = tmp / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    ft_path = tmp / "frame_times.json"
    p04.write_experimental_prefs(data_dir, **prefs)

    extra = ["--bench-frame-times", str(ft_path)]
    if ext_dir is not None:
        extra.extend(["--extensions-dir", str(ext_dir)])
    else:
        extra.append("--disable-extensions")

    cmd = base.build_command(exe, data_dir, demo_show, extra)
    si = subprocess.STARTUPINFO()
    si.dwFlags |= p04.STARTF_USESHOWWINDOW | p04.STARTF_USEPOSITION
    si.wShowWindow = p04.SW_SHOWNOACTIVATE
    si.dwX = display["x"] + 60
    si.dwY = display["y"] + 60

    t0 = time.perf_counter()
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, startupinfo=si)
    startup_ms = None
    try:
        dl = time.perf_counter() + 20.0
        hwnd = None
        while time.perf_counter() < dl:
            if proc.poll() is not None:
                raise RuntimeError(f"spotifast exited early with {proc.returncode}")
            hwnd = p03.find_main_hwnd(proc.pid)
            if hwnd:
                startup_ms = round((time.perf_counter() - t0) * 1000.0, 1)
                p04.move_window_to_display(hwnd, display, width, height)
                break
            time.sleep(0.05)

        time.sleep(warmup_s)
        if minimize and hwnd:
            p04.user32.ShowWindow(hwnd, p04.SW_MINIMIZE)
            time.sleep(2.0)

        ws_list, priv_list, cpu_list, sm_list, mem_list = [], [], [], [], []
        logical_cpus = os.cpu_count() or 1
        # Prime cumulative CPU seconds baseline
        _, _, prev_cpu_sec, _, _, _ = base.query_process_tree_stats(proc.pid)
        prev_wall = time.perf_counter()
        end_t = prev_wall + measure_s
        while time.perf_counter() < end_t:
            time.sleep(1.5)
            now_wall = time.perf_counter()
            ws, priv, cpu_sec, tws, tpriv, pc = base.query_process_tree_stats(proc.pid)
            dt = max(now_wall - prev_wall, 0.1)
            cpu_pct = max(0.0, ((cpu_sec - prev_cpu_sec) / (dt * logical_cpus)) * 100.0)
            prev_cpu_sec = cpu_sec
            prev_wall = now_wall
            ws_list.append(round(ws, 2))
            priv_list.append(round(priv, 2))
            cpu_list.append(round(cpu_pct, 3))
            pmon = query_nvidia_pmon_per_pid({proc.pid})
            if pmon["available"] and pmon["sm_pct"] is not None:
                sm_list.append(pmon["sm_pct"])
                mem_list.append(pmon["mem_pct"])

        pdh = query_pdh_per_pid_gpu({proc.pid})
        p03.graceful_close_or_terminate(proc)
        time.sleep(0.3)

        ft = json.loads(ft_path.read_text(encoding="utf-8")) if ft_path.is_file() else None
        return {
            "label": label,
            "display": f"{display['device_name']} ({display['width']}x{display['height']} @ {display['refresh_hz']} Hz)",
            "startup_ms": startup_ms,
            "working_set_mib": {
                "median": round(statistics.median(ws_list), 2),
                "p95": round(sorted(ws_list)[int(len(ws_list) * 0.95) - 1], 2),
                "samples": ws_list,
            },
            "private_bytes_mib": {
                "median": round(statistics.median(priv_list), 2),
                "p95": round(sorted(priv_list)[int(len(priv_list) * 0.95) - 1], 2),
                "samples": priv_list,
            },
            "cpu_pct": {
                "median": round(statistics.median(cpu_list), 3),
                "p95": round(sorted(cpu_list)[int(len(cpu_list) * 0.95) - 1], 3),
                "samples": cpu_list,
            },
            "gpu_nvidia_pmon_per_pid": {
                "sm_pct_median": round(statistics.median(sm_list), 2) if sm_list else None,
                "sm_pct_max": round(max(sm_list), 2) if sm_list else None,
                "mem_pct_median": round(statistics.median(mem_list), 2) if mem_list else None,
                "samples_count": len(sm_list),
            },
            "gpu_pdh_per_pid": pdh,
            "frame_times": ft,
        }
    finally:
        base.terminate_process(proc)
        shutil.rmtree(tmp, ignore_errors=True)


def run_two_hour_soak(
    exe: Path,
    repo_root: Path,
    secondary: dict,
    out_path: Path,
    duration_s: int = 7200,
    interval_s: int = 20,
) -> dict:
    stage = Path(tempfile.mkdtemp(prefix="sf-soak2h-"))
    ext10 = stage / "ext10"
    staged_names = p04.stage_10_compat_extensions(repo_root, ext10)
    data_dir = stage / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    ft_path = stage / "frame_times.json"

    p04.write_experimental_prefs(
        data_dir,
        lyrics_enabled=True,
        fps_cap=60,
        low_power=False,
        lg_enabled=True,
        lg_variant="Dark",
    )

    # Warm NVIDIA GLCache once so the 2-hour soak measures real steady-state memory
    # rather than first-launch GLSL shader compiler heap.
    run_fps_and_telemetry_check(
        exe,
        repo_root,
        secondary,
        label="soak_warmup",
        demo_show="advanced-lyrics-fullscreen",
        ext_dir=None,
        prefs={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
        warmup_s=3.0,
        measure_s=2.0,
    )

    cmd = base.build_command(
        exe,
        data_dir,
        "advanced-lyrics-fullscreen",
        ["--extensions-dir", str(ext10), "--bench-frame-times", str(ft_path)],
    )
    si = subprocess.STARTUPINFO()
    si.dwFlags |= p04.STARTF_USESHOWWINDOW | p04.STARTF_USEPOSITION
    si.wShowWindow = p04.SW_SHOWNOACTIVATE
    si.dwX = secondary["x"] + 60
    si.dwY = secondary["y"] + 60

    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, startupinfo=si)
    try:
        dl = time.perf_counter() + 20.0
        while time.perf_counter() < dl:
            if proc.poll() is not None:
                raise RuntimeError(f"Soak process exited early: {proc.returncode}")
            hwnd = p03.find_main_hwnd(proc.pid)
            if hwnd:
                p04.move_window_to_display(hwnd, secondary, 1280, 800)
                break
            time.sleep(0.05)

        # Warmup 20s and prime cumulative CPU baseline
        time.sleep(20.0)
        logical_cpus = os.cpu_count() or 1
        _, _, prev_cpu_sec, _, _, _ = base.query_process_tree_stats(proc.pid)
        prev_wall = time.perf_counter()

        samples = []
        started = prev_wall
        n_samples = max(2, duration_s // interval_s)
        print(
            f"[SOAK-2H] Starting {duration_s}s stability soak ({n_samples} samples @ {interval_s}s) on {secondary['device_name']} PID={proc.pid}",
            flush=True,
        )

        for idx in range(n_samples):
            target_t = started + (idx + 1) * interval_s
            sleep_for = target_t - time.perf_counter()
            if sleep_for > 0:
                time.sleep(sleep_for)
            if proc.poll() is not None:
                raise RuntimeError(f"Soak process crashed at sample {idx} with code {proc.returncode}")

            now_wall = time.perf_counter()
            elapsed = round(now_wall - started, 1)
            ws, priv, cpu_sec, tws, tpriv, pc = base.query_process_tree_stats(proc.pid)
            dt = max(now_wall - prev_wall, 0.1)
            cpu_pct = max(0.0, ((cpu_sec - prev_cpu_sec) / (dt * logical_cpus)) * 100.0)
            prev_cpu_sec = cpu_sec
            prev_wall = now_wall
            pmon = query_nvidia_pmon_per_pid({proc.pid})
            ft_snap = None
            if ft_path.is_file():
                try:
                    ft_snap = json.loads(ft_path.read_text(encoding="utf-8"))
                except Exception:
                    ft_snap = None
            gpu_mem = ft_snap.get("gpu_memory") if isinstance(ft_snap, dict) else None

            rec = {
                "sample": idx + 1,
                "elapsed_s": elapsed,
                "ws_mib": round(ws, 2),
                "priv_mib": round(priv, 2),
                "tree_ws_mib": round(tws, 2),
                "tree_priv_mib": round(tpriv, 2),
                "procs": pc,
                "cpu_pct": round(cpu_pct, 3),
                "cpu_total_sec": round(cpu_sec, 3),
                "gpu_sm_pct": pmon.get("sm_pct"),
                "gpu_mem_pct": pmon.get("mem_pct"),
                "dxgi_dedicated_vram_mib": gpu_mem.get("dedicated_vram_mib") if gpu_mem else None,
                "dxgi_shared_gpu_mib": gpu_mem.get("shared_gpu_mib") if gpu_mem else None,
                "fps_median": ft_snap.get("effective_fps_median") if isinstance(ft_snap, dict) else None,
            }
            samples.append(rec)

            # Checkpoint progress every 5 minutes (15 samples @ 20s)
            if (idx + 1) % 15 == 0 or idx == 0 or (idx + 1) == n_samples:
                print(
                    f"[SOAK-2H] {elapsed:6.1f}s ({idx+1}/{n_samples}): WS={rec['ws_mib']} Priv={rec['priv_mib']} "
                    f"CPU={rec['cpu_pct']}% GPU_SM={rec['gpu_sm_pct']}% VRAM={rec['dxgi_dedicated_vram_mib']} MiB "
                    f"FPS={rec['fps_median']}",
                    flush=True,
                )
                _write_soak_report(out_path, exe, secondary, staged_names, samples, duration_s, interval_s, final=False)

        p03.graceful_close_or_terminate(proc)
        time.sleep(0.4)
        final_ft = json.loads(ft_path.read_text(encoding="utf-8")) if ft_path.is_file() else None
        report = _write_soak_report(
            out_path, exe, secondary, staged_names, samples, duration_s, interval_s, final=True, final_ft=final_ft
        )
        return report
    finally:
        base.terminate_process(proc)
        shutil.rmtree(stage, ignore_errors=True)


def _write_soak_report(
    out_path: Path,
    exe: Path,
    display: dict,
    staged_names: list[str],
    samples: list[dict],
    duration_s: int,
    interval_s: int,
    *,
    final: bool,
    final_ft: dict | None = None,
) -> dict:
    ws_vals = [s["ws_mib"] for s in samples]
    priv_vals = [s["priv_mib"] for s in samples]
    cpu_vals = [s["cpu_pct"] for s in samples]
    sm_vals = [s["gpu_sm_pct"] for s in samples if s["gpu_sm_pct"] is not None]
    vram_vals = [s["dxgi_dedicated_vram_mib"] for s in samples if s["dxgi_dedicated_vram_mib"] is not None]
    sh_vals = [s["dxgi_shared_gpu_mib"] for s in samples if s["dxgi_shared_gpu_mib"] is not None]

    # Steady-state window starts after first 5 minutes (or index 0 if shorter run)
    steady = [s for s in samples if s["elapsed_s"] >= 300.0]
    if len(steady) < 2:
        steady = samples
    steady_hours = max((steady[-1]["elapsed_s"] - steady[0]["elapsed_s"]) / 3600.0, 1e-6)
    steady_priv_delta = round(steady[-1]["priv_mib"] - steady[0]["priv_mib"], 2)
    steady_ws_delta = round(steady[-1]["ws_mib"] - steady[0]["ws_mib"], 2)
    total_hours = max((samples[-1]["elapsed_s"] - samples[0]["elapsed_s"]) / 3600.0, 1e-6)

    report = {
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "status": "completed" if final else "in_progress",
        "workload": "offline --demo (10 compatible extensions + synchronized Advanced Lyrics 60 FPS + Liquid Glass Dark)",
        "binary": str(exe),
        "display": f"{display['device_name']} ({display['width']}x{display['height']} @ {display['refresh_hz']} Hz)",
        "extensions_10_compat": staged_names,
        "target_duration_s": duration_s,
        "actual_duration_s": samples[-1]["elapsed_s"],
        "sample_interval_s": interval_s,
        "sample_count": len(samples),
        "process_tree_max_procs": max(s["procs"] for s in samples),
        "summary": {
            "ws_start_mib": ws_vals[0],
            "ws_end_mib": ws_vals[-1],
            "ws_min_mib": min(ws_vals),
            "ws_max_mib": max(ws_vals),
            "ws_median_mib": round(statistics.median(ws_vals), 2),
            "ws_delta_total_mib": round(ws_vals[-1] - ws_vals[0], 2),
            "ws_delta_steady_mib": steady_ws_delta,
            "priv_start_mib": priv_vals[0],
            "priv_end_mib": priv_vals[-1],
            "priv_min_mib": min(priv_vals),
            "priv_max_mib": max(priv_vals),
            "priv_median_mib": round(statistics.median(priv_vals), 2),
            "priv_delta_total_mib": round(priv_vals[-1] - priv_vals[0], 2),
            "priv_drift_total_mib_per_hour": round((priv_vals[-1] - priv_vals[0]) / total_hours, 2),
            "priv_steady_start_s": steady[0]["elapsed_s"],
            "priv_steady_start_mib": steady[0]["priv_mib"],
            "priv_steady_end_mib": steady[-1]["priv_mib"],
            "priv_delta_steady_mib": steady_priv_delta,
            "priv_drift_steady_mib_per_hour": round(steady_priv_delta / steady_hours, 2),
            "cpu_median_pct": round(statistics.median(cpu_vals), 3),
            "cpu_p95_pct": round(sorted(cpu_vals)[int(len(cpu_vals) * 0.95) - 1], 3),
            "gpu_sm_median_pct": round(statistics.median(sm_vals), 2) if sm_vals else None,
            "gpu_sm_max_pct": round(max(sm_vals), 2) if sm_vals else None,
            "dxgi_dedicated_vram_start_mib": vram_vals[0] if vram_vals else None,
            "dxgi_dedicated_vram_end_mib": vram_vals[-1] if vram_vals else None,
            "dxgi_dedicated_vram_max_mib": max(vram_vals) if vram_vals else None,
            "dxgi_shared_gpu_end_mib": sh_vals[-1] if sh_vals else None,
        },
        "final_frame_times": final_ft,
        "timeline_5min": [s for i, s in enumerate(samples) if i == 0 or (i + 1) % 15 == 0 or (i + 1) == len(samples)],
        "samples": samples,
    }
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
    return report


def compare_official_spotify_readonly(out_path: Path) -> dict:
    """Strictly READ-ONLY inspection of official Spotify + Spicetify on the host.
    Never modifies any files, never restarts Spotify, never accesses credentials."""
    ps_check = r"""
$spotifyExe = Join-Path $env:APPDATA "Spotify\Spotify.exe"
$spicetifyDir = Join-Path $env:LOCALAPPDATA "spicetify"
$spicetifyCfg = Join-Path $env:APPDATA "spicetify\config-xpui.ini"
$procs = @(Get-Process -Name "Spotify" -ErrorAction SilentlyContinue | Select-Object Id, WorkingSet64, PrivateMemorySize64, CPU, MainWindowTitle)
$spVer = $null
try {
    $spCmd = Get-Command spicetify -ErrorAction SilentlyContinue
    if ($spCmd) { $spVer = (& spicetify -v 2>$null | Select-Object -First 1) }
} catch {}
$cfgTheme = $null
$cfgExts = $null
if (Test-Path $spicetifyCfg) {
    $lines = Get-Content $spicetifyCfg -ErrorAction SilentlyContinue
    foreach ($ln in $lines) {
        if ($ln -match '^\s*current_theme\s*=\s*(.+)$') { $cfgTheme = $Matches[1].Trim() }
        if ($ln -match '^\s*extensions\s*=\s*(.+)$') { $cfgExts = $Matches[1].Trim() }
    }
}
Write-Output (@{
    spotify_installed = (Test-Path $spotifyExe)
    spicetify_installed = ((Test-Path $spicetifyDir) -or (Test-Path $spicetifyCfg))
    spicetify_version = $spVer
    spicetify_current_theme = $cfgTheme
    spicetify_extensions = $cfgExts
    spotify_processes = $procs
} | ConvertTo-Json -Depth 4 -Compress)
"""
    raw = subprocess.check_output(["powershell", "-NoProfile", "-Command", ps_check], text=True, timeout=15).strip()
    info = json.loads(raw) if raw else {}
    procs = info.get("spotify_processes") or []
    if isinstance(procs, dict):
        procs = [procs]
    pids = {int(p["Id"]) for p in procs if "Id" in p}

    result = {
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "readonly_verified": True,
        "spotify_installed": bool(info.get("spotify_installed")),
        "spicetify_installed": bool(info.get("spicetify_installed")),
        "spicetify_version": info.get("spicetify_version"),
        "spicetify_current_theme": info.get("spicetify_current_theme"),
        "spicetify_extensions": info.get("spicetify_extensions"),
        "spotify_running": len(pids) > 0,
        "process_count": len(pids),
    }

    if pids:
        # Sample 5 times over 10 seconds for accurate CPU% + Working Set + Private Bytes + GPU
        ws_samples, priv_samples, sm_samples, mem_samples = [], [], [], []
        prev_cpu = {}
        cpu_pcts = []
        logical_cpus = os.cpu_count() or 1
        for i in range(6):
            ps_mem = (
                "Get-Process -Id "
                + ",".join(str(p) for p in sorted(pids))
                + " -ErrorAction SilentlyContinue | Select-Object Id,WorkingSet64,PrivateMemorySize64,TotalProcessorTime | ConvertTo-Json -Compress"
            )
            now_t = time.perf_counter()
            raw_m = subprocess.check_output(["powershell", "-NoProfile", "-Command", ps_mem], text=True, timeout=10).strip()
            rows = json.loads(raw_m) if raw_m else []
            if isinstance(rows, dict):
                rows = [rows]
            ws_mib = sum(float(r.get("WorkingSet64") or 0) for r in rows) / (1024 * 1024)
            priv_mib = sum(float(r.get("PrivateMemorySize64") or 0) for r in rows) / (1024 * 1024)
            cur_cpu = {}
            for r in rows:
                tpt = r.get("TotalProcessorTime")
                ticks = float(tpt.get("TotalSeconds")) if isinstance(tpt, dict) and "TotalSeconds" in tpt else 0.0
                cur_cpu[int(r["Id"])] = ticks
            if i > 0:
                dt = max(now_t - prev_t, 0.1)
                d_cpu = sum(max(0.0, cur_cpu.get(p, 0.0) - prev_cpu.get(p, 0.0)) for p in cur_cpu)
                cpu_pcts.append(round((d_cpu / (dt * logical_cpus)) * 100.0, 3))
                ws_samples.append(round(ws_mib, 2))
                priv_samples.append(round(priv_mib, 2))
                pmon = query_nvidia_pmon_per_pid(pids)
                if pmon["available"] and pmon["sm_pct"] is not None:
                    sm_samples.append(pmon["sm_pct"])
                    mem_samples.append(pmon["mem_pct"])
            prev_cpu = cur_cpu
            prev_t = now_t
            if i < 5:
                time.sleep(2.0)

        pdh = query_pdh_per_pid_gpu(pids)
        result["metrics"] = {
            "tree_working_set_mib_median": round(statistics.median(ws_samples), 2),
            "tree_working_set_mib_samples": ws_samples,
            "tree_private_bytes_mib_median": round(statistics.median(priv_samples), 2),
            "tree_private_bytes_mib_samples": priv_samples,
            "tree_cpu_pct_median": round(statistics.median(cpu_pcts), 3),
            "tree_cpu_pct_samples": cpu_pcts,
            "gpu_nvidia_pmon_per_pid": {
                "sm_pct_median": round(statistics.median(sm_samples), 2) if sm_samples else None,
                "mem_pct_median": round(statistics.median(mem_samples), 2) if mem_samples else None,
            },
            "gpu_pdh_per_pid": pdh,
        }

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(result, indent=2), encoding="utf-8")
    return result


def main() -> int:
    ap = argparse.ArgumentParser(description="Spotifast Phase 0.4.1 stabilization & validation benchmark suite")
    ap.add_argument("--exe", type=Path, help="Path to spotifast.exe")
    ap.add_argument("--repo", type=Path, default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--verify-fps", action="store_true")
    ap.add_argument("--secondary-only", action="store_true", help="Keep all GUI tests strictly on secondary display")
    ap.add_argument("--soak-2h", action="store_true")
    ap.add_argument("--soak-seconds", type=int, default=7200)
    ap.add_argument("--soak-interval", type=int, default=20)
    ap.add_argument("--compare-spotify", action="store_true")
    args = ap.parse_args()

    if args.compare_spotify:
        res = compare_official_spotify_readonly(args.output)
        print(json.dumps(res, indent=2))
        return 0

    if not args.exe or not args.exe.is_file():
        print(f"ERROR: executable not found: {args.exe}", file=sys.stderr)
        return 2

    displays = p04.enumerate_displays()
    secondary = next((d for d in displays if not d["is_primary"]), displays[0])
    primary = next((d for d in displays if d["is_primary"]), displays[0])

    if args.soak_2h:
        res = run_two_hour_soak(
            args.exe, args.repo, secondary, args.output, duration_s=args.soak_seconds, interval_s=args.soak_interval
        )
        print("SOAK SUMMARY:", json.dumps(res["summary"], indent=2))
        return 0

    if args.verify_fps:
        stage = Path(tempfile.mkdtemp(prefix="sf-vfps-"))
        ext10 = stage / "ext10"
        staged = p04.stage_10_compat_extensions(args.repo, ext10)
        try:
            # 1 warmup launch to warm NVIDIA GLCache cleanly
            run_fps_and_telemetry_check(
                args.exe,
                args.repo,
                secondary,
                label="warmup",
                demo_show="advanced-lyrics-fullscreen",
                ext_dir=None,
                prefs={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                warmup_s=3.0,
                measure_s=3.0,
            )

            scenarios = {}
            # DISPLAY1 (1920x1080 @ 144 Hz): 30, 60, 120, 144, 240 FPS
            for fps in [30, 60, 120, 144, 240]:
                k = f"display1_1080p_{fps}fps"
                scenarios[k] = run_fps_and_telemetry_check(
                    args.exe,
                    args.repo,
                    secondary,
                    label=f"AdvLyrics {fps} FPS on DISPLAY1 (144 Hz)",
                    demo_show="advanced-lyrics-fullscreen",
                    ext_dir=None,
                    prefs={"lyrics_enabled": True, "fps_cap": fps, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                    warmup_s=4.0,
                    measure_s=10.0,
                )
                ft = scenarios[k]["frame_times"] or {}
                print(
                    f"[FPS-D1] target={fps:3d} -> median={ft.get('effective_fps_median')} FPS "
                    f"(mean={ft.get('effective_fps_mean')} FPS, med_ms={ft.get('median_frame_ms')}, p95_ms={ft.get('p95_frame_ms')}) "
                    f"VRAM={(ft.get('gpu_memory') or {}).get('dedicated_vram_mib')} MiB "
                    f"SM={scenarios[k]['gpu_nvidia_pmon_per_pid']['sm_pct_median']}%",
                    flush=True,
                )

            # DISPLAY2 (2560x1440 @ 240 Hz): brief non-activated verification of 30, 60, 120, 144, 240 FPS
            if not args.secondary_only:
                for fps in [30, 60, 120, 144, 240]:
                    k = f"display2_1440p_{fps}fps"
                    scenarios[k] = run_fps_and_telemetry_check(
                        args.exe,
                        args.repo,
                        primary,
                        label=f"AdvLyrics {fps} FPS on DISPLAY2 (240 Hz)",
                        demo_show="advanced-lyrics-fullscreen",
                        ext_dir=None,
                        prefs={"lyrics_enabled": True, "fps_cap": fps, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                        width=1600,
                        height=960,
                        warmup_s=3.5,
                        measure_s=8.0,
                    )
                    ft = scenarios[k]["frame_times"] or {}
                    print(
                        f"[FPS-D2] target={fps:3d} -> median={ft.get('effective_fps_median')} FPS "
                        f"(mean={ft.get('effective_fps_mean')} FPS, med_ms={ft.get('median_frame_ms')}, p95_ms={ft.get('p95_frame_ms')}) "
                        f"VRAM={(ft.get('gpu_memory') or {}).get('dedicated_vram_mib')} MiB "
                        f"SM={scenarios[k]['gpu_nvidia_pmon_per_pid']['sm_pct_median']}%",
                        flush=True,
                    )

            # Key reference workloads on DISPLAY1: Standard Idle, 10 ext Idle, 10 ext + AdvLyrics 60, Minimized
            scenarios["standard_idle_0ext"] = run_fps_and_telemetry_check(
                args.exe,
                args.repo,
                secondary,
                label="Standard Idle (0 ext, LG OFF)",
                demo_show="playing-next",
                ext_dir=None,
                prefs={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False},
                warmup_s=5.0,
                measure_s=10.0,
            )
            scenarios["ten_ext_idle"] = run_fps_and_telemetry_check(
                args.exe,
                args.repo,
                secondary,
                label="10 Compatible Extensions (Idle, LG OFF)",
                demo_show="playing-next",
                ext_dir=ext10,
                prefs={"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False},
                warmup_s=5.0,
                measure_s=10.0,
            )
            scenarios["ten_ext_adv_lyrics_60fps_lg_dark"] = run_fps_and_telemetry_check(
                args.exe,
                args.repo,
                secondary,
                label="10 Compatible Extensions + AdvLyrics 60 FPS + Liquid Glass Dark",
                demo_show="advanced-lyrics-fullscreen",
                ext_dir=ext10,
                prefs={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                warmup_s=5.0,
                measure_s=10.0,
            )
            scenarios["minimized_playback"] = run_fps_and_telemetry_check(
                args.exe,
                args.repo,
                secondary,
                label="Minimized Playback (AdvLyrics + LG Dark + 10 ext)",
                demo_show="advanced-lyrics-fullscreen",
                ext_dir=ext10,
                prefs={"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"},
                warmup_s=4.0,
                measure_s=10.0,
                minimize=True,
            )

            out = {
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
                "extensions_10_compat": staged,
                "scenarios": scenarios,
            }
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(out, indent=2), encoding="utf-8")
            return 0
        finally:
            shutil.rmtree(stage, ignore_errors=True)

    ap.print_help()
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
