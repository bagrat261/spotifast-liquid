# Third-Party Notices & Test Fixture Provenance

This repository is an experimental fork of **Spotifast** (`https://github.com/crmne/spotifast`, MIT License, Copyright © Carmine Paolino and contributors). All original Spotifast copyright notices and licenses are preserved intact.

## Unmodified Spicetify Extension Test Fixtures (29 Extensions)

To verify real-world Spicetify extension compatibility without altering upstream JavaScript source code, **29 unmodified, appropriately licensed extensions** are stored strictly as **automated test fixtures**.

- **23 MIT-licensed community extensions** live in `tests/fixtures/spicetify_extensions/`.
- **6 official LGPL-2.1 `spicetify/cli` extensions** live in a segregated test-only directory `tests/fixtures/spicetify_extensions_lgpl/` alongside the verbatim upstream `LICENSE` (LGPL-2.1). They are **never compiled into, embedded in, or linked with `spotifast.exe`**, keeping the compiled Spotifast binary 100% MIT-compatible.
- No GPL-licensed extensions, ad-blockers, DRM bypasses, or proprietary Spotify assets are included.

Every fixture's SHA-256 digest is verified on every test run by `tests/spicetify_compat_regression.rs`.

### MIT-Licensed Community Fixtures (`tests/fixtures/spicetify_extensions/`)

| Fixture File | Upstream Repository | Commit SHA | License | SHA-256 |
|---|---|---|---|---|
| `skipOrPlayLikedSongs.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `8da01b8c59cdca580248368592d8d50c68d0c1da9ce1d8126123a6fbbf1f2c56` |
| `seekSong.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `fca3ad20a64a4a55d103c4b92a24f57d8c6b51a6debd8c69047346d33e9e2e67` |
| `seekSongMyKeybinds.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `bbe77e3b8dcd2eb6d95456f8a948187eff8546ed5563aa4cbec37a34a86f93b2` |
| `playEnhancedSongs.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `e6e15278b82f2ae46da66459b4a4ccda4aad6aa73538b13ab35f6efcaa7cb2f8` |
| `sortByPlayCount.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `e64d5fe0181f48a7f9457701c8a545269afb544a2fb385cec6c9bf279fbf9376` |
| `sortByRating.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `c8c99d40e8416a9b0eb16bd84fba64c0e34791876cbcad886db664c456391133` |
| `spotifyBackup.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `75562d4df29943bba87b965ecea5332f2883574637ef93f201ff3849ec538b24` |
| `spotifyGenres.js` | `https://github.com/tetrax10/spicetify-extensions` | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `eea8c5ac1b91f23f12453cb4c2bd65cc4fe86323512d7b151131054ed3869e21` |
| `wikify.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `25c3a3600d99cfcd79cf008573f20bc2a26b57305093d093107576a9bf781f75` |
| `songstats.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `b0e70ebf9479de1ed3c17c8addcc5b1f5ff6bda3b4dbea23fe8cd8eb2958f342` |
| `featureshuffle.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `c986c8cbe386ee047c3ec06c09b8bc41fdbd1fe0408b30f92030a69865fe5cb0` |
| `formatColors.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `3f1adb9b7751e7962e9c5b0011f1d2f788aaeb94c0d038f42cbb27e5e7fae863` |
| `oldSidebar.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `6dfbd54c7bc1ef08e59bfeacd92f46ee176390d9f496ab11e66bfd86d04f27d7` |
| `phraseToPlaylist.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `d20c71462f60f6e1e2d7c4eb122762b78b98915e18b0b5cf2f8c15aa893a015c` |
| `writeify.js` | `https://github.com/rxri/spicetify-extensions` | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `428f3aca28d168c2e7d9f79647c0646a98f15e5178dc142138f2265f2a595e22` |
| `playNext.js` | `https://github.com/daksh2k/Spicetify-stuff` | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `feb22d110f8b018ae4484a3670945a16dd633512c877eff9824ac2a1556463a1` |
| `volumePercentage.js` | `https://github.com/daksh2k/Spicetify-stuff` | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `6d7d77ee108b7fda99933f9f0843a45f632471d124f8aa52750d7272f6ff9011` |
| `savePlaylists.js` | `https://github.com/daksh2k/Spicetify-stuff` | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `9eedf1bf5f0fb375ee8d2b019347b6620c490228994a641e7a97935a3e38dba4` |
| `keyboardShortcutMy.js` | `https://github.com/daksh2k/Spicetify-stuff` | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `46dfc24c51b287c60f910863e788768f105c4a282cbe08c417e6d9f9c0dfaa39` |
| `autoSkip.js` | `https://github.com/daksh2k/Spicetify-stuff` | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `fbcec374bbef4eaf66d9a197c6bd83df16795fc379e3318580913b9f9d384bf6` |
| `queueTime.js` | `https://github.com/theblockbuster1/spicetify-extensions` | `9454b55e454fb354ecedcf3f72c5a4f0a9671651` | MIT | `35dd2c202241fc0d2750ebcdea19560936d4f204ece2d20da02833eb93ab73e5` |
| `CoverAmbience.js` | `https://github.com/theblockbuster1/spicetify-extensions` | `9454b55e454fb354ecedcf3f72c5a4f0a9671651` | MIT | `20a0066e9f4bc2a653264e3504af45b5b85e51e35373f022effb29efa4d490d3` |
| `getCanvas.js` | `https://github.com/itsmeow/spicetify-canvas` | `02318f300fc5dde257af9348c8c752f7d566ccff` | MIT | `a5dcfb945bd0976e611a2a576b899d4fb0529945159db334adde9a3a4bf51d80` |

### Segregated LGPL-2.1 Official Spicetify CLI Test Fixtures (`tests/fixtures/spicetify_extensions_lgpl/`)

Source: `https://github.com/spicetify/cli` @ commit `1246195f8ea5d3c4d4233643e81422cff7a54c23`, License: **GNU Lesser General Public License v2.1** (verbatim license text stored at `tests/fixtures/spicetify_extensions_lgpl/LICENSE`). Used exclusively as external file-read inputs during `cargo test`.

| Fixture File | SHA-256 |
|---|---|
| `autoSkipExplicit.js` | `86793667d2ad8ab4461e553102f27edfca3ed51927aee9838a7f2e96b36dfe38` |
| `autoSkipVideo.js` | `bde4553b6303b17dd6ef17f22649bba977d14096fe8060204a0329a46afe3cb9` |
| `trashbin.js` | `8f3fe503226ba82b281c07d50a39b08a8f53ff8f5d0dd5e9476edd62c927e14c` |
| `keyboardShortcut.js` | `218da325d55f0f5f299083027d73f01e9152f137c1e85dfc23bd3846e4f2c87f` |
| `loopyLoop.js` | `4b5704b53b0f258ebfba4b553f18ebb0b0d4e822bd2d0b8fa77ea7af042bad9a` |
| `shuffle+.js` | `99d9a57f0c6878153e8aeaed30c879570e92e3096bdf8e389680db27fcc5f255` |

## Upstream License Notices

- **tetrax10/spicetify-extensions**: MIT License, Copyright (c) 2022-present Tetrax-10.
- **rxri/spicetify-extensions**: MIT License, Copyright (c) 2021-present CharlieS1103 & rxri contributors.
- **daksh2k/Spicetify-stuff**: MIT License, Copyright (c) 2021 Daksh.
- **theblockbuster1/spicetify-extensions**: MIT License, Copyright (c) 2022 Theblockbuster1.
- **itsmeow/spicetify-canvas**: MIT License, Copyright (c) 2021 itsmeow.
- **spicetify/cli**: GNU Lesser General Public License v2.1, Copyright (c) Spicetify contributors (segregated test fixtures only).
- **rquickjs / QuickJS-NG**: MIT License, Copyright (c) QuickJS-NG & rquickjs contributors.
