# Third-Party Notices

This experimental fork preserves all upstream copyright notices and licenses of Spotifast (`LICENSE`), adds `rquickjs` for embedded JavaScript execution, and includes unmodified MIT-licensed Spicetify extension fixtures exclusively under `tests/fixtures/spicetify_extensions/` for automated compatibility regression testing.

---

## 1. Upstream Spotifast

- **Repository**: <https://github.com/crmne/spotifast>
- **Upstream Base Commit**: `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17` (`v0.18.0`)
- **License**: MIT License (see [`LICENSE`](LICENSE))

---

## 2. Embedded JavaScript Engine (`rquickjs` / QuickJS-NG)

- **Crate**: `rquickjs` `0.15.0` (<https://crates.io/crates/rquickjs>)
- **Upstream QuickJS-NG**: <https://github.com/quickjs-ng/quickjs>
- **License**: MIT License

---

## 3. Unmodified Spicetify Extension Test Fixtures (`tests/fixtures/spicetify_extensions/`)

Every `.js` file below was copied **byte-for-byte without modification** from its permissive MIT-licensed upstream repository. SHA-256 digests are enforced automatically by [`tests/spicetify_compat_regression.rs`](tests/spicetify_compat_regression.rs).

| File | Upstream Repository | Commit SHA | License | SHA-256 |
| --- | --- | --- | --- | --- |
| `skipOrPlayLikedSongs.js` | <https://github.com/Tetrax-10/Spicetify-Extensions> | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `8da01b8c59cdca580248368592d8d50c68d0c1da9ce1d8126123a6fbbf1f2c56` |
| `seekSong.js` | <https://github.com/Tetrax-10/Spicetify-Extensions> | `26c608469889a415534e29d5382b3039aed1d426` | MIT | `fca3ad20a64a4a55d103c4b92a24f57d8c6b51a6debd8c69047346d33e9e2e67` |
| `wikify.js` | <https://github.com/rxri/spicetify-extensions> | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `25c3a3600d99cfcd79cf008573f20bc2a26b57305093d093107576a9bf781f75` |
| `songstats.js` | <https://github.com/rxri/spicetify-extensions> | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `b0e70ebf9479de1ed3c17c8addcc5b1f5ff6bda3b4dbea23fe8cd8eb2958f342` |
| `featureshuffle.js` | <https://github.com/rxri/spicetify-extensions> | `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936` | MIT | `c986c8cbe386ee047c3ec06c09b8bc41fdbd1fe0408b30f92030a69865fe5cb0` |
| `playNext.js` | <https://github.com/daksh2k/Spicetify-stuff> | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `feb22d110f8b018ae4484a3670945a16dd633512c877eff9824ac2a1556463a1` |
| `queueTime.js` | <https://github.com/Theblockbuster1/spicetify-extensions> | `9454b55e454fb354ecedcf3f72c5a4f0a9671651` | MIT | `35dd2c202241fc0d2750ebcdea19560936d4f204ece2d20da02833eb93ab73e5` |
| `volumePercentage.js` | <https://github.com/daksh2k/Spicetify-stuff> | `c53c30ab246ff32673bef24527e1a62fd935c7bf` | MIT | `6d7d77ee108b7fda99933f9f0843a45f632471d124f8aa52750d7272f6ff9011` |

### MIT License Notices for Test Fixtures

- **Tetrax-10/Spicetify-Extensions**: Copyright (c) 2022 - present Tetrax-10 — MIT License
- **rxri/spicetify-extensions**: Copyright (c) 2021-2023 CharlieS1103; Copyright (c) 2024 ririxi — MIT License
- **daksh2k/Spicetify-stuff**: Copyright (c) 2021 Daksh Khurana — MIT License
- **Theblockbuster1/spicetify-extensions**: Copyright (c) 2022 Theblockbuster1 — MIT License

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 4. External Benchmark & Reference Corpus (Not Redistributed in Repository)

Additional scaling benchmark scripts (`getCanvas.js` from `itsmeow/Spicetify-Canvas`, MIT @ `02318f300fc5dde257af9348c8c752f7d566ccff`; `oldSidebar.js` from `rxri/spicetify-extensions`, MIT @ `5da6cf1bb723f9efd0177f5fa4f4673b9e0c0936`) and LGPL-2.1 official `spicetify/cli` extensions (`autoSkipExplicit.js`, `autoSkipVideo.js`, `loopyLoop.js`, `trashbin.js`) were inspected/tested externally from local clones outside this repository and are not redistributed inside this MIT repository.
