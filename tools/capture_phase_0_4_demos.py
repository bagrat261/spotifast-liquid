#!/usr/bin/env python3
"""
Captures Phase 0.4 screenshots (--demo-shot) and live H.264 .mp4 recordings
strictly on the secondary monitor (DISPLAY1, SW_SHOWNOACTIVATE) into a
git-ignored output directory outside the repository.
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wintypes
import json
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark_spotifast as base  # noqa: E402
import benchmark_phase_0_3 as p03  # noqa: E402
import benchmark_phase_0_4 as p04  # noqa: E402

user32 = ctypes.windll.user32
SW_SHOWNOACTIVATE = 4
STARTF_USESHOWWINDOW = 0x00000001
STARTF_USEPOSITION = 0x00000004

try:
    ctypes.windll.shcore.SetProcessDpiAwareness(2)  # Per-monitor DPI aware
except Exception:
    try:
        user32.SetProcessDPIAware()
    except Exception:
        pass


def get_window_rect(hwnd: int) -> tuple[int, int, int, int]:
    rect = wintypes.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(rect))
    w = max(16, (rect.right - rect.left) & ~1)
    h = max(16, (rect.bottom - rect.top) & ~1)
    return int(rect.left), int(rect.top), w, h


def take_screenshot(
    exe: Path,
    demo_show: str,
    out_png: Path,
    display: dict,
    prefs: dict | None = None,
    width: int = 1280,
    height: int = 800,
) -> None:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-p04-shot-"))
    data_dir = tmp_dir / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    if prefs:
        p04.write_experimental_prefs(data_dir, **prefs)
    out_png.parent.mkdir(parents=True, exist_ok=True)
    try:
        si = subprocess.STARTUPINFO()
        si.dwFlags |= STARTF_USEPOSITION | STARTF_USESHOWWINDOW
        si.dwX = display["x"] + 60
        si.dwY = display["y"] + 60
        si.wShowWindow = SW_SHOWNOACTIVATE
        cmd = [
            str(exe),
            "--demo",
            "--demo-data",
            str(data_dir),
            "--demo-size",
            f"{width}x{height}",
            "--demo-show",
            demo_show,
            "--demo-shot",
            str(out_png),
        ]
        res = subprocess.run(cmd, startupinfo=si, capture_output=True, text=True, timeout=45)
        if not out_png.is_file() or out_png.stat().st_size == 0:
            raise RuntimeError(
                f"Screenshot failed for {demo_show} (rc={res.returncode}): {res.stderr.strip()}"
            )
        print(f"  [SHOT] {out_png.name} ({out_png.stat().st_size // 1024} KiB)", flush=True)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def record_clip(
    exe: Path,
    ffmpeg_exe: str,
    demo_show: str,
    out_mp4: Path,
    display: dict,
    *,
    prefs: dict | None = None,
    duration_s: int = 5,
    width: int = 1280,
    height: int = 760,
) -> None:
    tmp_dir = Path(tempfile.mkdtemp(prefix="spotifast-p04-rec-"))
    data_dir = tmp_dir / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    if prefs:
        p04.write_experimental_prefs(data_dir, **prefs)
    out_mp4.parent.mkdir(parents=True, exist_ok=True)
    try:
        si = subprocess.STARTUPINFO()
        si.dwFlags |= STARTF_USEPOSITION | STARTF_USESHOWWINDOW
        si.dwX = display["x"] + max(20, (display["width"] - width) // 2)
        si.dwY = display["y"] + max(20, (display["height"] - height) // 2)
        si.wShowWindow = SW_SHOWNOACTIVATE

        cmd = base.build_command(exe, data_dir, demo_show, [])
        proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, startupinfo=si)
        try:
            deadline = time.perf_counter() + 18.0
            hwnd = None
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Demo exited early for {demo_show}: {proc.returncode}")
                hwnd = p03.find_main_hwnd(proc.pid)
                if hwnd is not None:
                    p04.move_window_to_display(hwnd, display, width, height)
                    break
                time.sleep(0.03)
            if hwnd is None:
                raise TimeoutError(f"Window did not appear for {demo_show}")

            time.sleep(2.5)
            rx, ry, rw, rh = get_window_rect(hwnd)
            # Clamp strictly inside secondary display bounds so primary monitor is never captured
            rx = max(display["x"], rx)
            ry = max(display["y"], ry)
            rw = min(rw, display["x"] + display["width"] - rx) & ~1
            rh = min(rh, display["y"] + display["height"] - ry) & ~1

            ff_cmd = [
                ffmpeg_exe,
                "-y",
                "-f",
                "gdigrab",
                "-framerate",
                "30",
                "-offset_x",
                str(rx),
                "-offset_y",
                str(ry),
                "-video_size",
                f"{rw}x{rh}",
                "-i",
                "desktop",
                "-t",
                str(duration_s),
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "21",
                "-pix_fmt",
                "yuv420p",
                str(out_mp4),
            ]
            ff_res = subprocess.run(ff_cmd, capture_output=True, text=True, timeout=duration_s + 25)
            if ff_res.returncode != 0 or not out_mp4.is_file():
                raise RuntimeError(f"ffmpeg failed ({ff_res.returncode}): {ff_res.stderr[-400:]}")
            print(
                f"  [VIDEO] {out_mp4.name} ({rw}x{rh}, {duration_s}s, {out_mp4.stat().st_size // 1024} KiB)",
                flush=True,
            )
        finally:
            p03.graceful_close_or_terminate(proc)
            base.terminate_process(proc)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Capture Phase 0.4 screenshots and live demo videos")
    parser.add_argument(
        "--exe",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe"),
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\phase-0.4-demos"),
    )
    args = parser.parse_args()
    if not args.exe.is_file():
        print(f"Missing release exe: {args.exe}", file=sys.stderr)
        return 2

    displays = p04.enumerate_displays()
    secondary = next((d for d in displays if not d["is_primary"]), displays[0])
    print(f"Capturing on secondary display: {secondary['device_name']} {secondary['width']}x{secondary['height']} @ {secondary['refresh_hz']}Hz", flush=True)

    shots = [
        ("01_karaoke_fullscreen_v04.png", "advanced-lyrics-fullscreen", {"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": False}),
        ("02_karaoke_oled_cinema.png", "advanced-lyrics-cinema", {"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Oled"}),
        ("03_lyrics_sync_editor.png", "lyrics-editor", {"lyrics_enabled": True, "fps_cap": 60, "low_power": False, "lg_enabled": False}),
        ("04_liquid_glass_dark_v04.png", "liquid-glass-dark", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"}),
        ("05_liquid_glass_oled.png", "liquid-glass-oled", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Oled"}),
        ("06_liquid_glass_light_v04.png", "liquid-glass-light", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Light"}),
        ("07_theme_manager.png", "theme-manager", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"}),
        ("08_native_marketplace.png", "marketplace", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": False}),
    ]

    for fname, mode, prefs in shots:
        take_screenshot(args.exe, mode, args.out_dir / fname, secondary, prefs=prefs)

    ffmpeg_exe = shutil.which("ffmpeg")
    if ffmpeg_exe:
        clips = [
            ("demo_01_karaoke_feathered_144hz.mp4", "advanced-lyrics-fullscreen", {"lyrics_enabled": True, "fps_cap": 144, "low_power": False, "lg_enabled": False}, 6),
            ("demo_02_liquid_glass_oled.mp4", "liquid-glass-oled", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Oled"}, 5),
            ("demo_03_marketplace_and_theme.mp4", "marketplace", {"lyrics_enabled": False, "fps_cap": 60, "low_power": False, "lg_enabled": True, "lg_variant": "Dark"}, 5),
        ]
        for fname, mode, prefs, dur in clips:
            record_clip(args.exe, ffmpeg_exe, mode, args.out_dir / fname, secondary, prefs=prefs, duration_s=dur)
    else:
        print("ffmpeg not found on PATH; skipped MP4 recording", file=sys.stderr)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
