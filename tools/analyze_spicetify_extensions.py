#!/usr/bin/env python3
"""
Static dependency analyzer for Spicetify extensions.

Scans real Spicetify extension JS/TS source files to inventory:
  - Spicetify.* namespaces and member calls
  - DOM selectors and mutation APIs
  - React / ReactDOM / ReactComponent dependencies
  - CSS variables (--spice-*)
  - Browser / Web platform APIs (timers, localStorage, fetch, WebSocket, clipboard, AudioContext)
  - SPDX licenses, upstream URLs, and commit SHAs

Strictly excludes ad-blocking or subscription/DRM bypass scripts.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
from collections import Counter
from pathlib import Path

EXCLUDED_NAMES = (
    "adblock",
    "blockthespot",
    "spotx",
    "bypass",
    "noads",
    "no-ads",
    "spicedl",
)

SPICETIFY_API_RE = re.compile(r"\bSpicetify\.([A-Za-z_$][A-Za-z0-9_$]*)(?:\.([A-Za-z_$][A-Za-z0-9_$]*))?")
DOM_QUERY_RE = re.compile(
    r"\bdocument\.(querySelector|querySelectorAll|getElementById|getElementsByClassName|getElementsByTagName|createElement)\s*\(\s*['\"`]([^'\"`]{1,120})['\"`]"
)
CSS_VAR_RE = re.compile(r"--spice-[a-zA-Z0-9-]+")
MUTATION_OBSERVER_RE = re.compile(r"\bMutationObserver\b")
WEB_APIS = {
    "setTimeout/setInterval": re.compile(r"\b(setTimeout|setInterval)\b"),
    "localStorage": re.compile(r"\blocalStorage\b"),
    "fetch": re.compile(r"\bfetch\s*\("),
    "WebSocket": re.compile(r"\bnew\s+WebSocket\b"),
    "navigator.clipboard": re.compile(r"navigator\.clipboard"),
    "AudioContext": re.compile(r"\b(AudioContext|webkitAudioContext)\b"),
    "Canvas": re.compile(r"getContext\s*\(\s*['\"]2d['\"]|createElement\s*\(\s*['\"]canvas['\"]"),
    "window.open": re.compile(r"\bwindow\.open\b"),
    "document.head/style": re.compile(r"createElement\s*\(\s*['\"]style['\"]|document\.head\.append"),
}

TIER_A_SAFE_NS = {
    "Player",
    "URI",
    "LocalStorage",
    "ContextMenu",
    "ContextMenuV2",
    "Menu",
    "Topbar",
    "Playbar",
    "PopupModal",
    "showNotification",
    "Keyboard",
    "SVGIcons",
    "Config",
    "Queue",
    "Tippy",
    "TippyProps",
    "Locale",
    "Events",
    "addToQueue",
    "removeFromQueue",
}


def git_info(repo_dir: Path) -> tuple[str, str]:
    try:
        sha = subprocess.check_output(
            ["git", "-C", str(repo_dir), "rev-parse", "HEAD"], text=True
        ).strip()
    except Exception:
        sha = "unknown"
    try:
        url = subprocess.check_output(
            ["git", "-C", str(repo_dir), "config", "--get", "remote.origin.url"],
            text=True,
        ).strip()
    except Exception:
        url = "unknown"
    return url, sha


def detect_license(repo_dir: Path, fallback: str = "UNKNOWN") -> str:
    for fname in ("LICENSE", "LICENSE.md", "LICENSE.txt", "COPYING"):
        p = repo_dir / fname
        if p.is_file():
            text = p.read_text(encoding="utf-8", errors="ignore")[:2000]
            if "MIT License" in text or "Permission is hereby granted, free of charge" in text:
                return "MIT"
            if "ISC License" in text:
                return "ISC"
            if "GNU LESSER GENERAL PUBLIC LICENSE" in text:
                return "LGPL-2.1"
            if "GNU GENERAL PUBLIC LICENSE" in text and "Version 3" in text:
                return "GPL-3.0"
            if "GNU AFFERO GENERAL PUBLIC LICENSE" in text:
                return "AGPL-3.0"
            if "Apache License" in text:
                return "Apache-2.0"
            if "BSD" in text:
                return "BSD"
    return fallback


def analyze_file(
    name: str,
    file_path: Path,
    repo_dir: Path,
    category: str,
    license_hint: str = "UNKNOWN",
) -> dict:
    raw = file_path.read_bytes()
    text = raw.decode("utf-8", errors="ignore")
    sha256 = hashlib.sha256(raw).hexdigest()
    repo_url, repo_sha = git_info(repo_dir)
    spdx = detect_license(repo_dir, license_hint)

    namespaces: Counter[str] = Counter()
    members: Counter[str] = Counter()
    for m in SPICETIFY_API_RE.finditer(text):
        ns = m.group(1)
        sub = m.group(2)
        namespaces[ns] += 1
        if sub:
            members[f"{ns}.{sub}"] += 1

    dom_selectors: list[str] = []
    created_tags: Counter[str] = Counter()
    for m in DOM_QUERY_RE.finditer(text):
        method, arg = m.group(1), m.group(2)
        if method == "createElement":
            created_tags[arg.lower()] += 1
        else:
            if arg not in dom_selectors:
                dom_selectors.append(arg)

    css_vars = sorted(set(CSS_VAR_RE.findall(text)))
    uses_mutation_observer = bool(MUTATION_OBSERVER_RE.search(text))
    web_apis = sorted(k for k, rx in WEB_APIS.items() if rx.search(text))

    ns_set = set(namespaces.keys())
    uses_react = bool(
        ns_set & {"React", "ReactDOM", "ReactComponent", "ReactHook", "ReactQuery"}
    )
    uses_cosmos = "CosmosAsync" in ns_set or "CosmosAPI" in ns_set or "GraphQL" in ns_set
    uses_platform = "Platform" in ns_set
    spotify_dom_selectors = [
        s
        for s in dom_selectors
        if any(
            tok in s
            for tok in (
                ".main-",
                ".Root__",
                ".playback-bar",
                ".volume-bar",
                ".player-controls",
                ".os-viewport",
                "[data-testid",
                "#main",
            )
        )
    ]

    # Classify tier honestly based on actual detected dependencies
    if uses_react and (len(spotify_dom_selectors) >= 2 or "ReactDOM" in ns_set):
        tier = "Tier C (Needs Optional WebView)"
        reason = "Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree"
    elif (
        uses_mutation_observer
        or len(spotify_dom_selectors) >= 3
        or "AudioContext" in web_apis
        or "Canvas" in web_apis
    ):
        tier = "Tier D (Unsupported DOM/WebAudio Patcher)"
        reasons = []
        if uses_mutation_observer or len(spotify_dom_selectors) >= 3:
            reasons.append(f"mutates Spotify DOM ({len(spotify_dom_selectors)} internal selectors)")
        if "AudioContext" in web_apis:
            reasons.append("requires browser WebAudio AudioContext")
        if "Canvas" in web_apis:
            reasons.append("requires HTML5 Canvas overlay")
        reason = "; ".join(reasons)
    elif uses_cosmos or uses_react or len(spotify_dom_selectors) > 0 or "WebSocket" in web_apis or "fetch" in web_apis:
        tier = "Tier B (Partial / Degraded Native)"
        reasons = []
        if uses_cosmos:
            reasons.append("uses Spicetify.CosmosAsync/GraphQL")
        if spotify_dom_selectors:
            reasons.append(f"queries {len(spotify_dom_selectors)} Spotify DOM selector(s)")
        if "fetch" in web_apis or "WebSocket" in web_apis:
            reasons.append("uses external network fetch/WebSocket (blocked by default sandbox policy)")
        if uses_react:
            reasons.append("touches Spicetify.ReactComponent/React")
        reason = "; ".join(reasons)
    else:
        tier = "Tier A (Native Direct Compatible)"
        reason = "Uses core Spicetify JS APIs backed natively by QuickJS + egui"

    return {
        "name": name,
        "category": category,
        "file": str(file_path),
        "bytes": len(raw),
        "sha256": sha256,
        "repo_url": repo_url,
        "repo_commit": repo_sha,
        "license": spdx,
        "spicetify_namespaces": sorted(namespaces.keys()),
        "top_members": [k for k, _ in members.most_common(12)],
        "dom_selectors": dom_selectors[:20],
        "spotify_dom_selectors": spotify_dom_selectors[:15],
        "created_tags": sorted(created_tags.keys()),
        "uses_mutation_observer": uses_mutation_observer,
        "css_vars": css_vars[:20],
        "web_apis": web_apis,
        "uses_react": uses_react,
        "uses_cosmos": uses_cosmos,
        "uses_platform": uses_platform,
        "tier": tier,
        "tier_reason": reason,
    }


def collect_extensions(ref_root: Path) -> list[tuple[str, Path, Path, str, str]]:
    items: list[tuple[str, Path, Path, str, str]] = []

    # 1. Official spicetify/cli extensions (10)
    cli_repo = ref_root / "cli"
    ext_dir = cli_repo / "Extensions"
    if ext_dir.is_dir():
        for p in sorted(ext_dir.glob("*.js")):
            items.append((f"cli/{p.name}", p, cli_repo, "Official CLI", "LGPL-2.1"))

    # 2. Curated community extensions (>= 22 diverse real extensions, zero adblockers)
    comm = ref_root / "community"
    explicit_targets = [
        # daksh2k/Spicetify-stuff (MIT)
        ("daksh2k/playNext.js", comm / "daksh2k-spicetify-stuff/Extensions/playNext.js", comm / "daksh2k-spicetify-stuff", "Queue/Playback", "MIT"),
        ("daksh2k/volumePercentage.js", comm / "daksh2k-spicetify-stuff/Extensions/volumePercentage.js", comm / "daksh2k-spicetify-stuff", "UI/Volume", "MIT"),
        ("daksh2k/savePlaylists.js", comm / "daksh2k-spicetify-stuff/Extensions/savePlaylists.js", comm / "daksh2k-spicetify-stuff", "Library", "MIT"),
        ("daksh2k/auto-skip", comm / "daksh2k-spicetify-stuff/Extensions/auto-skip/dist/autoSkip.js", comm / "daksh2k-spicetify-stuff", "Playback", "MIT"),
        ("daksh2k/full-screen", comm / "daksh2k-spicetify-stuff/Extensions/full-screen/dist/fullScreen.js", comm / "daksh2k-spicetify-stuff", "Display", "MIT"),
        # Tetrax-10/Spicetify-Extensions (MIT)
        ("tetrax10/seekSong.js", comm / "tetrax10-spicetify-extensions/Seek-Song/seekSong.js", comm / "tetrax10-spicetify-extensions", "Playback", "MIT"),
        ("tetrax10/skipOrPlayLikedSongs.js", comm / "tetrax10-spicetify-extensions/Skip-or-Play-Liked-Songs/skipOrPlayLikedSongs.js", comm / "tetrax10-spicetify-extensions", "Playback", "MIT"),
        ("tetrax10/sortByPlayCount.js", comm / "tetrax10-spicetify-extensions/Sort-by-Play-Count/sortByPlayCount.js", comm / "tetrax10-spicetify-extensions", "Playlist", "MIT"),
        ("tetrax10/spotifyGenres.js", comm / "tetrax10-spicetify-extensions/Spotify-Genres/spotifyGenres.js", comm / "tetrax10-spicetify-extensions", "Metadata", "MIT"),
        ("tetrax10/spotifyBackup.js", comm / "tetrax10-spicetify-extensions/Spotify-Backup/spotifyBackup.js", comm / "tetrax10-spicetify-extensions", "Library", "MIT"),
        ("tetrax10/playEnhancedLikedSongs.js", comm / "tetrax10-spicetify-extensions/Play-Enhanced-Liked-Songs/playEnhancedLikedSongs.js", comm / "tetrax10-spicetify-extensions", "Playback", "MIT"),
        # Theblockbuster1/spicetify-extensions (MIT)
        ("theblockbuster1/sleepTimer.js", comm / "theblockbuster1-spicetify-extensions/SleepTimer/sleepTimer.js", comm / "theblockbuster1-spicetify-extensions", "Playback", "MIT"),
        ("theblockbuster1/queueTime.js", comm / "theblockbuster1-spicetify-extensions/QueueTime/queueTime.js", comm / "theblockbuster1-spicetify-extensions", "Queue/UI", "MIT"),
        ("theblockbuster1/coverAmbience.js", comm / "theblockbuster1-spicetify-extensions/CoverAmbience/coverAmbience.js", comm / "theblockbuster1-spicetify-extensions", "Theme/CSS", "MIT"),
        # rxri/spicetify-extensions (MIT)
        ("rxri/featureshuffle.js", comm / "rxri-spicetify-extensions/featureshuffle/featureshuffle.js", comm / "rxri-spicetify-extensions", "Playback", "MIT"),
        ("rxri/songstats.js", comm / "rxri-spicetify-extensions/songstats/songstats.js", comm / "rxri-spicetify-extensions", "Metadata/Modal", "MIT"),
        ("rxri/wikify.js", comm / "rxri-spicetify-extensions/wikify/wikify.js", comm / "rxri-spicetify-extensions", "Metadata/Modal", "MIT"),
        ("rxri/phraseToPlaylist.js", comm / "rxri-spicetify-extensions/phraseToPlaylist/phraseToPlaylist.js", comm / "rxri-spicetify-extensions", "Playlist", "MIT"),
        ("rxri/oldSidebar.js", comm / "rxri-spicetify-extensions/old-sidebar/oldSidebar.js", comm / "rxri-spicetify-extensions", "UI/DOM", "MIT"),
        # ohitstom/spicetify-extensions (GPL-3.0)
        ("ohitstom/sleepTimer.js", comm / "ohitstom-spicetify-extensions/sleepTimer/sleepTimer.js", comm / "ohitstom-spicetify-extensions", "Playback", "GPL-3.0"),
        ("ohitstom/quickQueue.js", comm / "ohitstom-spicetify-extensions/quickQueue/quickQueue.js", comm / "ohitstom-spicetify-extensions", "Queue", "GPL-3.0"),
        ("ohitstom/playbarClock.js", comm / "ohitstom-spicetify-extensions/playbarClock/playbarClock.js", comm / "ohitstom-spicetify-extensions", "UI/Playbar", "GPL-3.0"),
        ("ohitstom/volumePercentage.js", comm / "ohitstom-spicetify-extensions/volumePercentage/volumePercentage.js", comm / "ohitstom-spicetify-extensions", "UI/Volume", "GPL-3.0"),
        ("ohitstom/toggleDJ.js", comm / "ohitstom-spicetify-extensions/toggleDJ/toggleDJ.js", comm / "ohitstom-spicetify-extensions", "Playback", "GPL-3.0"),
        # Other top community extensions
        ("hoeci/sort-play.js", comm / "hoeci-sort-play/sort-play.js", comm / "hoeci-sort-play", "Playlist/UI", "MIT"),
        ("theRealPadster/hidePodcasts.js", comm / "therealpadster-hide-podcasts/hidePodcasts.js", comm / "therealpadster-hide-podcasts", "UI/DOM", "GPL-3.0"),
        ("itsmeow/getCanvas.js", comm / "itsmeow-spicetify-canvas/Extensions/getCanvas.js", comm / "itsmeow-spicetify-canvas", "Media/DOM", "MIT"),
    ]

    for name, path, repo, cat, lic in explicit_targets:
        if any(ex in name.lower() for ex in EXCLUDED_NAMES):
            continue
        if path.is_file():
            items.append((name, path, repo, cat, lic))
        else:
            # Try finding matching js file in parent folder
            parent = path.parent
            if parent.is_dir():
                cands = [c for c in parent.rglob("*.js") if not c.name.endswith(".config.js")]
                if cands:
                    items.append((name, cands[0], repo, cat, lic))

    return items


def main() -> int:
    parser = argparse.ArgumentParser(description="Analyze Spicetify extensions")
    parser.add_argument(
        "--ref-root",
        type=Path,
        default=Path(r"C:\Users\shama\.gemini\antigravity\scratch\spicetify-reference"),
    )
    parser.add_argument("--json-out", required=True, type=Path)
    args = parser.parse_args()

    targets = collect_extensions(args.ref_root)
    results = [analyze_file(*t) for t in targets]

    ns_counts: Counter[str] = Counter()
    tier_counts: Counter[str] = Counter()
    web_counts: Counter[str] = Counter()
    css_var_counts: Counter[str] = Counter()
    dom_selector_counts: Counter[str] = Counter()

    for r in results:
        tier_counts[r["tier"]] += 1
        for ns in r["spicetify_namespaces"]:
            ns_counts[ns] += 1
        for w in r["web_apis"]:
            web_counts[w] += 1
        for v in r["css_vars"]:
            css_var_counts[v] += 1
        for s in r["spotify_dom_selectors"]:
            dom_selector_counts[s] += 1

    summary = {
        "total_analyzed": len(results),
        "tier_distribution": dict(tier_counts.most_common()),
        "spicetify_namespace_frequency": dict(ns_counts.most_common()),
        "web_api_frequency": dict(web_counts.most_common()),
        "top_css_variables": dict(css_var_counts.most_common(25)),
        "top_spotify_dom_selectors": dict(dom_selector_counts.most_common(25)),
        "extensions": results,
    }

    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"Analyzed {len(results)} real Spicetify extensions -> {args.json_out}")
    print("Tier distribution:")
    for k, v in tier_counts.most_common():
        print(f"  {k}: {v}")
    print("Top 12 Spicetify namespaces:")
    for k, v in ns_counts.most_common(12):
        print(f"  Spicetify.{k}: {v}/{len(results)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
