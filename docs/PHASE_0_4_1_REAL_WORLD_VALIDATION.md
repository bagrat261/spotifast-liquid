# Phase 0.4.1 — Real-World Validation Report (Auth, Live Lyrics, Visual Polish & Official Spotify Audit)

- **Date**: 2026-12-18
- **Branch**: `exp/phase-0.4.1-stabilization-validation` (branched from tag `phase-0.4-final` @ `56df17c`)
- **Upstream Base**: `crmne/spotifast` `main` @ `f2c2d40a` (`v0.18.0`, MIT)
- **Constraint Compliance**: Zero WebView/Electron added; zero host Spotify/Spicetify files read for credentials or modified; zero fabricated live playback results or word-level timestamps.

---

## 1. Real Spotify Authentication, Playback & Connect Readiness (Item 2)

Spotifast's native Spotify authentication and playback stack (`src/auth.rs`, `src/credentials.rs`, `src/api/client.rs`, `src/api/gateway.rs`, `src/backend.rs`, `src/player.rs`, `src/sink.rs`, `src/eq.rs`, `src/vis.rs`, `src/zeroconf.rs`, `src/sonos.rs`, `src/cast.rs`, `src/soloist/`, `src/ui/winamp/`) remains intact and verified by **1,980 passing library unit tests** (including PKCE OAuth, Windows Credential Manager / DPAPI session restoration, queue contract, playback seeking, Connect/Cast/Sonos discovery, local files, and Winamp/WMP skins).

### Strict User-Controlled Authentication Policy
- Spotifast **never** extracts, copies, or reads tokens from `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, or `%APPDATA%\spicetify`.
- Interactive Spotify sign-in requires the user's own personal Spotify Developer Client ID (`Redirect URI: http://127.0.0.1:8989/login`, Web API enabled) and browser approval by the user.
- Because no user Spotify credentials were provided or accessed during automated testing, live Spotify account playback is **not fabricated** and remains **user-executed** using the standalone portable build at `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\spotifast.exe`.

### User-Controlled Live Verification Checklist
Launch `spotifast-portable-v0.4.1-win64\spotifast.exe` (without `--demo`) and verify:
1. **OAuth Login & Session Restoration**: Paste Client ID -> **Sign in with Spotify** -> approve in browser -> close and relaunch `spotifast.exe` -> confirm automatic session restoration from Windows Credential Manager (`spotifast-data\` isolated).
2. **Local Playback (`librespot` / `Soloist`) & Volume**: Open device picker -> **Set up playback here** -> approve playback -> play a Premium track -> adjust volume/mute and verify audio + equalizer + post-EQ visualizers.
3. **Seeking & Playback Position**: Drag scrubber and click synced lyrics lines -> confirm audio and karaoke clock jump immediately without drift.
4. **Library, Search, Playlists & Queue**: Browse Liked Songs/Playlists, run live Search, edit an owned playlist, add to Queue and use **Play next**.
5. **Spotify Connect / Cast / Sonos**: Open device picker -> transfer playback to/from another Spotify Connect device on the LAN -> verify remote volume & track sync.
6. **Classic Features Preserved**: Toggle Winamp Mini Player (`Ctrl+M`), switch themes, and switch between Classic Lyrics and Native Advanced Lyrics (Fullscreen / Cinema / Sidebar).

---

## 2. Live Automatic Multi-Language Lyrics Validation (Item 3)

We validated Spotifast's compiled provider pipeline (`spotifast::lyrics_engine::providers::fetch_lrclib_rich`) directly against the live public **LRCLIB** API (`https://lrclib.net/api`, polite `1.1 s` spacing, descriptive `User-Agent: Spotifast/0.18.0 (https://spotifast.rocks)`, zero Spotify credentials sent) across **12 real tracks spanning English, Japanese, Korean, and Russian**.

Raw JSON artifact: [`docs/benchmarks/phase_0_4_1_real_lyrics_validation.json`](benchmarks/phase_0_4_1_real_lyrics_validation.json)  
Reproducible integration test: `cargo test --no-default-features --features extensions,demo --test phase_0_4_1_validation live_lrclib_multilingual_real_tracks -- --ignored --nocapture`

| # | Lang | Artist — Track | Album | Match Score | Δ Duration | Latency | Lines (Interludes) | Reported Precision | Word-Timed Lines | Romanized / Furigana Lines |
|---|---|---|---|---:|---:|---:|---:|---|---:|---|
| 1 | EN | Daft Punk — *Instant Crush* | Random Access Memories | 260 | `+1000 ms` | `630 ms` | 80 (5) | **`Line`** | `0` | `0 / 0` (Latin skipped) |
| 2 | EN | The Weeknd — *Blinding Lights* | After Hours | 260 | `-40 ms` | `105 ms` | 37 (1) | **`Line`** | `0` | `0 / 0` (Latin skipped) |
| 3 | EN | Radiohead — *Creep* | Pablo Honey | 260 | `+360 ms` | `103 ms` | 37 (2) | **`Line`** | `0` | `0 / 0` (Latin skipped) |
| 4 | JA | YOASOBI — *アイドル* | THE BOOK 3 | 260 | `-1000 ms` | `104 ms` | 76 (3) | **`Line`** | `0` | **`74 rom / 52 furi`** |
| 5 | JA | Kenshi Yonezu — *Lemon* | STRAY SHEEP | 260 | `+200 ms` | `103 ms` | 37 (0) | **`Line`** | `0` | **`37 rom / 33 furi`** |
| 6 | JA | YOASOBI — *夜に駆ける* | THE BOOK | 360 | `+42 ms` | `255 ms` | 56 (7) | **`Line`** | `0` | **`56 rom / 45 furi`** |
| 7 | KO | BTS — *Dynamite* | BE | 260 | `-54 ms` | `144 ms` | 57 (1) | **`Line`** | `0` | `0 / 0` (English lyrics) |
| 8 | KO | IU — *밤편지* | Palette | 305 | `0 ms` | `247 ms` | 27 (0) | **`Line`** | `0` | **`27 / 27` Revised Romanization** |
| 9 | KO | NewJeans — *Ditto* | OMG | 260 | `+493 ms` | `104 ms` | 44 (3) | **`Line`** | `0` | **`29 / 44` Hangul lines romanized** |
| 10 | RU | Кино — *Группа крови* | Группа крови | 260 | `-1000 ms` | `113 ms` | 25 (4) | **`Line`** | `0` | **`25 / 25` Cyrillic translit.** |
| 11 | RU | Земфира — *Искала* | Прости меня моя любовь | 260 | `0 ms` | `103 ms` | 27 (2) | **`Line`** | `0` | **`27 / 27` Cyrillic translit.** |
| 12 | RU | Molchat Doma — *Судно (Борис Рыжий)* | Этажи | 260 | `0 ms` | `101 ms` | 28 (5) | **`Line`** | `0` | **`28 / 28` Cyrillic translit.** |

### Honest Timing Availability Finding
- **12 / 12 (100%)** real multilingual tracks resolved automatically with tight duration matching (`<= 1.0 s`) and `101–630 ms` latency.
- **12 / 12** live public LRCLIB records contained standard `[mm:ss.xx]` line-level timestamps (`TimingPrecision::Line`), and **0 / 12** carried Enhanced LRC word-level `<mm:ss.xx>` tags.
- Spotifast strictly preserves this distinction: **zero word-level timestamps are fabricated** from line-level LRCLIB responses. True word/syllable timing (`TimingPrecision::Word` / `TimingPrecision::Syllable`) activates automatically only when supplied by authentic TTML, Enhanced LRC (`.elrc`), Spotify `SYLLABLE_SYNCED` session lyrics, or user-authored edits in the native Lyrics Sync Editor — and is transparently labeled in the UI attribution pill (`Syllable-synced`, `Word-synced`, `Line-synced`, or `Unsynced`).
- Note on Japanese romanization: Spotifast's pure-Rust offline kanji table covers common lyrical kanji (`33–52` furigana lines per song), while uncommon kanji compounds (e.g., `無敵` in *アイドル*) remain preserved as kanji rather than guessed incorrectly.

---

## 3. Liquid Glass & Advanced Lyrics Visual Polish (Item 8)

Based on visual inspection of Phase 0.4 captures and live GPU rendering on both `1080p @ 144 Hz` and `1440p @ 240 Hz` displays, Phase 0.4.1 applied four targeted visual refinements:

1. **Translucent Glass Provider & Precision Attribution Pill (`src/ui/advanced_lyrics.rs`)**: Added a compact, high-contrast frosted pill badge directly in Fullscreen and Cinema modes reporting exact timing precision and provider provenance (e.g., `Syllable-synced · Demo TTML` or `Line-synced · LRCLIB`).
2. **Fullscreen Cover Specular Catchlight (`src/ui/advanced_lyrics.rs`)**: Added a refined top-edge specular rim over the fullscreen album cover card so it harmonizes visually with the surrounding Liquid Glass surface.
3. **Curved Floating Capsule Specular Inset (`src/ui/liquid_shader.rs`)**: Increased horizontal inset of `paint_glass_specular_rim` from `radius * 0.65` to `radius * 0.92` (`>= 10 px`), eliminating subtle specular overshoot on pill-shaped floating playback bars and capsule controls.
4. **Liquid Glass Light Panel Definition & High-Contrast Marketplace Controls (`src/ui/liquid_shader.rs`, `src/ui/marketplace.rs`)**: Added a crisp subtle dark outer silhouette hairline (`rgba(20, 28, 44, 24)`) to Light Liquid Glass panels for instant separation against bright dynamic backdrops, and replaced low-contrast bare checkboxes in `Dialog::Marketplace` with high-contrast bordered pill toggles (`Safe Mode`, `Installed only`) and bordered card action buttons (`Install…`, `Update`, `Pin`, `Rollback`, `Uninstall`).

Fresh Phase 0.4.1 visual verification screenshots (stored outside git at `C:\Users\shama\.gemini\antigravity\scratch\phase-0.4.1-demos\`):
- `01_karaoke_fullscreen_v041.png`
- `02_karaoke_oled_cinema_v041.png`
- `03_liquid_glass_light_v041.png`
- `04_native_marketplace_v041.png`

---

## 4. Official Spotify + Spicetify Read-Only Host Comparison Status (Item 7)

Ran `tools/benchmark_phase_0_4_1.py --compare-spotify` in strictly **read-only** mode (zero writes, zero restarts, zero credential access, never touching `%APPDATA%\Spotify` or `%LOCALAPPDATA%\spicetify`).

Raw JSON artifact: [`docs/benchmarks/phase_0_4_1_spotify_comparison.json`](benchmarks/phase_0_4_1_spotify_comparison.json)

| Check | Observed Value |
|---|---|
| `readonly_verified` | `true` |
| `spotify_installed` | `true` (`%APPDATA%\Spotify\Spotify.exe` present) |
| `spicetify_installed` | `true` |
| `spicetify_version` | `2.46.7` |
| `spicetify_current_theme` | `marketplace` |
| `spicetify_extensions` | *(empty string)* |
| `spotify_running` | **`false`** (`0` active `Spotify.exe` processes during probe) |

Because official Spotify was **not running** on the host during automated validation (and launching it automatically could trigger background updates or interfere with the user's account/session), no live official Spotify RAM/CPU/VRAM numbers are fabricated. Whenever the user launches official Spotify + Spicetify manually, exact side-by-side multi-process Working Set, Private Bytes, CPU%, and per-PID `nvidia-smi pmon` / DXGI metrics can be captured non-invasively in 12 seconds by running:

```powershell
python tools\benchmark_phase_0_4_1.py --compare-spotify --output docs\benchmarks\phase_0_4_1_spotify_comparison.json
```
