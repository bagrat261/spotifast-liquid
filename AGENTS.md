# Spotifast agent guide

Follow `CONTRIBUTING.md`; it is the canonical product and contribution policy.
These instructions add implementation constraints for coding agents.

## Product boundaries

- Keep Spotifast a small native Spotify client. Do not add a browser engine,
  telemetry, a hosted backend, or alternate sources for Spotify audio.
- Built-in playback capabilities come from librespot. The explicitly approved
  optional Soloist integration uses Spotify's own player and documented API.
  Do not advertise a capability merely because its name appears in a protobuf
  or enum. Do not bypass DRM or claim a delivered lossless format Soloist does
  not report.
- Do not broaden a task into adjacent features or a general refactor. Preserve
  existing user behaviour unless the task explicitly changes it.
- Do not add a setting without the maintainer's approval in the issue first;
  prefer a good default, a shortcut or a command (`CONTRIBUTING.md`, Settings).

## Architecture

- `src/ui/` draws views and emits `Action`s. Apply actions after drawing in
  `src/app.rs`; do not mutate application state from inside a borrowed view.
- Network and playback work belongs on the runtime in `src/backend.rs` or in
  the player engine in `src/player.rs`, never as blocking work on the UI
  thread.
- File writes that wait for the disk (anything through `fastframe_file`)
  never run on the UI thread: encode there and hand the bytes to the app's
  `fastframe_file::Writer`. fastframe_file's guard panics in debug builds.
- Keep platform integrations behind target-specific modules or `cfg` blocks.
  A fix for one platform must keep the other two targets compiling.
- Settings and state files must remain readable, backward compatible, and
  atomically written. Never log credentials or authorization responses.
- Prefer existing dependencies. Explain any new crate in `Cargo.toml` next to
  the dependency when the reason is not obvious.
- For dependency fixes, use a fork under `github.com/crmne/` pinned to a
  commit and contribute the fix upstream. Only the maintainer creates those
  forks; in a contributor's pull request, send the fix upstream and ask for it
  to be carried. Use the fork until a release includes the fix; do not copy
  dependency source into this repository. Never point a dependency at any other
  fork or source (see Pull requests below):
  `.github/scripts/check-dependency-sources.py` fails CI on one.
- egui and winit come from forks shared with ZapFast, RekordFlash and TonePush
  (crmne/egui apps-0.38, crmne/winit apps-0.30); move all their crates to a
  new revision together. On Wayland, eframe from that fork paces frames by
  the compositor's frame callbacks instead of a vsync swap, so a hidden window
  cannot freeze the app (#266). Do not add a vsync decision of our own.
- The egui fork shapes right-to-left runs in their own direction but leaves
  them in logical order. Pass logical text to `crate::bidi`, which reorders
  the laid-out runs; never reorder the string before layout.

Read `docs/_reference/how-it-connects.md` before changing authentication,
Spotify requests, Connect, credential storage, or network behaviour. Read
`docs/_reference/queue.md` before touching the queue: its rules are the
contract, and the queue tests in `src/app.rs` enforce them. Read the
nearby module tests before changing a state machine or API fallback.

`docs/_reference/what-spotify-allows.md` lists what the Web API, the
librespot session, and librespot playback each offer, and the requests
none of them can serve (pins synchronised with Spotify, folder editing,
Smart Shuffle, lossless, local files, and more), each with its reason.
Before building or promising a Spotify-facing feature, and before answering
an issue that asks for one, find it there. A request in the last section is
answered with that reason and closed, not worked on; if the reason has
lapsed because librespot or the Web API gained the capability, update the
page in the same change.

The interface is optimistic, always. A control shows its result the
moment it is used: a double-clicked song is the playing song, Next pops
the queue's head, an added song has its row. The backend then makes it
true and Spotify's state catches up behind; an answer that still tells
the story from before the user's action is stale, so hold the shown
state and ask again rather than let the lagging answer undo what the
user just did. Nothing the user did may ever flicker away and come back.

Every visualiser, the spectrum analyser, the oscilloscope, and MilkDrop,
shows the signal post-equalizer and pre-volume: the EQ shapes what is
heard so the picture follows it, and the volume knob never moves the
picture. Zero volume still dances.

## Issue communication

- Write public replies for the reporter, not as an engineering investigation
  log. Keep them short, direct, and in plain language.
- A reply should move the issue forward: make the maintainer's decision, say
  that a fix is planned or in progress, or ask for one specific thing needed
  next. Include technical detail only when the reporter needs it to act.
- When a valid issue has a clear, bounded fix that can be implemented now,
  implement it instead of posting the proposed design in the issue. Do not use
  public comments as notes to yourself or as a substitute for doing the work.
- Close a bug once its fix is on `main` and the relevant checks pass. State
  which commit fixes it and whether it is released. Reporter confirmation is
  welcome, but is not a routine requirement for closure; reopen if the problem
  persists after updating. Keep an issue open when the fix is still uncertain
  or only part of the report has been addressed.
- Never post two maintainer comments in a row on the same issue or pull
  request. If nobody has replied since the last maintainer comment, edit that
  comment instead.
- Keep private investigation notes out of the public thread. Do not post a
  second comment merely to document more analysis.
- Never use em dashes. Use a full stop, comma, colon, or parentheses instead.

## Interface review

- Distinguish an internal UI refactor from an interface redesign. Moving
  navigation or controls, regrouping menus, changing the application shell,
  window chrome, panel ownership or sizing, responsive breakpoints, spacing,
  or visual hierarchy is a redesign even when behavior still works.
- Call out every user-visible interface change at the top of a pull request
  review. Correct code and green CI do not make a redesign merge-ready.
- Require explicit maintainer approval of the visual scope before merging an
  interface redesign. Conditional approval to assess code quality is not
  approval of changed appearance or interaction.
- Inspect before-and-after evidence at representative window sizes and in both
  light and dark themes. If that evidence is missing, request it.
- Keep visual evidence in the pull request, in the format under "Visual
  reviews" in `CONTRIBUTING.md`: matching captures attached to the description
  or a comment, Before and After side by side for both themes at narrow and
  normal sizes, and relevant interaction states. Attach an interactive
  comparison, or the index for a batch (PR numbers, a selector, Previous/Next
  controls and links to individual comparisons), as a self-contained HTML
  file, or publish it outside the repository, and link it. Never commit
  captures, comparison pages or recordings:
  `.github/scripts/check-review-evidence.py` fails CI on them.
- Record approval and requested adjustments by PR number in the triage ledger.
  Keep visual approval separate from outstanding implementation or test gates.
  Do not ask again for unchanged approved scope after a rebase. A concrete
  requested adjustment is authorization to make that adjustment and update its
  evidence; ask again only for scope beyond the approval or request.

<!-- github-automation: pull-requests -->
## Pull requests

This section is maintained account-wide by
[crmne/github-automation](https://github.com/crmne/github-automation) and is
replaced when that policy changes. Do not edit it here. If it does not fit this
repository, say so in a review or issue, and put repository-specific rules in a
separate section, which takes precedence.

Review evidence stays out of the repository. Before-and-after screenshots,
captures, comparison pages, recordings, and anything else made to show
reviewers a change go in the pull request description or its comments: attach
the files there, or link a page published elsewhere. Only media the project
itself uses, such as documentation figures, release-note images, and app
assets, belongs in the repository.

Dependencies come from their package registry, such as crates.io, RubyGems, or
npm, or from repositories the maintainer controls, under `github.com/crmne/`
or this repository's own organization. A git dependency, or a patch, override,
or replace entry, may point only at such a repository, and adding or changing
one needs the maintainer's explicit approval. Never point a dependency at a
contributor's fork or any other source the maintainer does not control. When a
dependency needs a fix, send it upstream and ask the maintainer to carry it in
a fork they control until a release includes it.

Reviewers treat either problem in a pull request as a blocker.
<!-- /github-automation: pull-requests -->

## Branches

Work on `main`. Commit there directly, one topic per commit, each
compiling and passing the checks on its own. Feature branches and pull
requests are for outside contributors; the maintainer's own work, and
work done with the maintainer, does not go through them.

Keep `main` linear. Squash outside pull requests into one focused commit,
preserving contributor credit. Never create or push merge commits, including
local `git merge --no-ff` commits that bypass GitHub's squash-only setting.
When updating a local checkout, use fast-forward-only pulls; rebase unpublished
local commits if needed. Before pushing, verify that the commits being added
contain no merge commits. Rewriting published history requires explicit
maintainer approval and an exact force-with-lease guard; keep a recovery ref.

## Disk use

Builds go through [mbx](https://mr-boxington.jdx.dev), enabled for mise users
by `mise.toml` (run `mise trust` once in each new checkout or worktree, or
mise refuses to run `cargo` there). It keeps compiled work in one shared
store, places each checkout's `target/` under a disk budget, and collects old
outputs on its own. Plain `cargo` still works for contributors who do not use
mise or mbx.

- Give each worktree and each parallel agent its own target directory. A
  worktree's own `target/` is enough, and mbx manages it; a second build in
  the same checkout uses `CARGO_TARGET_DIR=target/<name>`, which stays inside
  the managed target. Never point builds at a shared target directory: Cargo's
  lock serializes them, one worktree's test run can execute another's binary,
  and the store already shares compiled outputs.
- Never vary `codegen-units` or other compiler flags per agent. Each variant
  is a separate cache entry and fills the disk.
- Do not `cargo clean` to save space. `mbx gc --dry-run` previews collection
  and `mbx gc` runs it now; `mbx cache stats` shows what is held.
- When a build is colder than expected, `mbx explain --last` says what missed
  the cache and why.
- Never put build output or large scratch files in `/tmp`. It is a small
  in-memory filesystem with a per-user quota, and filling it breaks every
  shell on the machine.
- Delete one-off QA, packaging, and release-validation directories (under
  `.cache/` or `~/.cache/`) once their result is recorded.

## Definition of done

- Add focused regression tests for changed behaviour. Use the `demo` feature
  for deterministic UI coverage and screenshots.
- Update the README and docs when user-visible behaviour, settings, files, or
  network access changes.
- Run the full checks from `CONTRIBUTING.md`. Do not weaken a lint, delete a
  test, or add an `allow` merely to make CI green without explaining why the
  underlying rule does not apply.
- Report platform coverage honestly. Do not claim a platform was tested when
  it was only compiled or reasoned about.

## Releases

A release is not the tag alone. Do these in order:

1. Change the `Cargo.toml` version, add the matching release to the Flatpak
   metainfo, and update the lockfile with a build.
   The Nix package reads the lockfile itself, so it needs no hash. Verify
   `nix build .#default` locally or in CI. Wait for every required CI job on the release commit before tagging.
   Commit and push this before the tag so the binaries report the right
   version. Include written notes in `packaging/release-notes/vVERSION.md`
   so the release publishes the real description immediately. For a stable
   release, the same commit sets `docs/_config.yml` `spotifast_version` and
   `docs/_data/versions.yml`: the selector carries only the latest stable
   version, so replace its version entry, make it `current`, and point it at
   `/download/`. Do not retain older version entries; they remain available
   through the Changelog link. A prerelease leaves both alone.
2. Push the `v*` tag, which triggers the release workflow. Wait for every
   required artifact and `checksums.txt`, then verify the published written
   notes, screenshot and download links. Never publish generated placeholder notes.
3. A prerelease stops here. Keep the stable version current on the website,
   Homebrew, and AUR. The prerelease remains available from GitHub's releases
   page.
4. For a stable release, the release workflow deploys the website once the
   GitHub release is published: the site at `/` is built from the newest
   tag, whose docs now name the new version, so the download page never
   points at files that do not exist yet. Check that
   https://spotifast.rocks/download/ names the new version. Push no docs
   change to `main` between the tag and the published release, since that
   deploy would build `/` from the new tag early.
5. Update the Homebrew cask in the maintainer's tap and the AUR package from
   the release's `checksums.txt`. The packaging workflow handles configured
   destinations when `PUBLISH_HOMEBREW` and `PUBLISH_AUR` are enabled. Otherwise
   use the in-repository packaging CLI to prepare, review and publish them;
   see `PACKAGING.md`. Native package validation remains required.

Before writing release notes, read the previous two stable releases and match
their style. Start with a short plain-language summary, use `New` and `Fixed`
sections as applicable, lead each item with a bold user-facing result, credit
contributors and reporters with the relevant issue or pull request numbers,
include a `Thanks` section, and end with the full changelog link. Do not leave
the generated notes in place or introduce a different section scheme for
ordinary improvements.

Skipping an applicable step ships a release that lies somewhere; the dropdown
was forgotten once already.

---

## Experimental Fork Addendum — Phase 0.1–0.4.1 Native Spicetify Compatibility

> **Agent Handoff**: Start with [`HANDOFF.md`](HANDOFF.md) and [`docs/CURRENT_STATE.md`](docs/CURRENT_STATE.md) for full cross-agent context, open threads, and user workflow preferences (including keeping test/benchmark runs lean and fast unless explicitly asked otherwise).

This branch (`exp/phase-0.4.1-stabilization-validation`, forked from upstream `main` at
commit `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17`) adds a modular, sandboxed
JavaScript extension compatibility layer without replacing Spotifast's native
`egui` UI or playback engines.

- Keep all Spicetify compatibility code encapsulated under `src/extensions/`
  gated by the `extensions` Cargo feature, with minimal hooks in
  `src/entrypoint.rs`, `src/model.rs`, `src/app.rs`, and `src/ui/`.
- Preserve upstream mergeability: do not refactor unrelated upstream modules,
  do not edit the `github-automation: pull-requests` section above, and keep
  `main` untouched at the upstream baseline commit.
- Never block the `egui` UI thread on QuickJS execution or disk writes: the
  extension host runs on a dedicated worker thread (`spotifast-ext-host`) and
  publishes immutable `Arc<ExtensionUiSnapshot>` updates back to `src/app.rs`.
- Never enable `rquickjs`'s `rust-alloc` feature (it disables QuickJS's built-in
  `Runtime::set_memory_limit` accounting).
- Never expose OAuth tokens, refresh tokens, `librespot` credentials, or
  unrestricted filesystem/shell/network access to JavaScript extensions.
- Never modify any existing host Spotify or Spicetify installation; always use
  Spotifast's own config/state directories or `--demo-data` /
  `--extensions-dir` overrides in tests and benchmarks.
- Keep `docs/CURRENT_STATE.md` and `GEMINI.md` synchronized after each
  milestone.
- Phase 0.1 (`phase-0.1-final` @ `f862ace`), Phase 0.2 (`phase-0.2-final` @
  `c7cabe8`), Phase 0.3 (`phase-0.3-final` @ `978e199`), and Phase 0.4
  (`exp/phase-0.4-real-world-usability`, with `main` untouched at `f2c2d40a`)
  are complete. Phase 0.4 adds unified automatic multi-provider lyrics
  retrieval (`src/lyrics_engine/providers.rs`: priority ordering, duration
  matching, instrumental detection, bounded negative cache, token-free
  `rustls`-ring HTTP client, attribution diagnostics), native Lyrics
  Synchronization Editor (`src/lyrics_engine/editor.rs`, `src/ui/lyrics_editor.rs`:
  line/word editing, Tap-to-Sync, live preview, Undo/Redo, TTML/ELRC/LRC/Plain
  export), feathered progressive karaoke highlight & true-black Liquid Glass
  OLED shader (`src/ui/{advanced_lyrics,liquid_shader,liquid_glass}.rs`),
  Native Theme Manager (`src/ui/theme_manager.rs`: Original/Dark/OLED/Light
  presets, curated & custom RGB schemes, live preview/revert, `.ini`/`.json`
  export), and Secure Native Extension & Theme Marketplace
  (`src/extensions/marketplace.rs`, `src/ui/marketplace.rs`: Spicetify
  `manifest.json` import, SHA-256 verification, Zip-Slip/Zip-Bomb/SSRF defense,
  explicit user approval gate, version pinning, atomic rollback, Safe Mode).
  Phase 0.4.1 (`exp/phase-0.4.1-stabilization-validation`, preserving tag
  `phase-0.4-final` @ `56df17c`) adds an exact phase-locked FPS pacer with
  scoped Windows `timeBeginPeriod(1)` (`src/ui/frame_pacer.rs`), native
  per-process DXGI Dedicated/Shared VRAM telemetry (`src/gpu_telemetry.rs`),
  bounded exponential artwork retry backoff (`src/images.rs`: `ArtLoader`,
  `LyricsBackdrop`, `SoftenedCovers`) + QuickJS periodic GC & snapshot
  deduplication + detached VDOM pruning (`src/extensions/{host.rs,bootstrap.js}`),
  Marketplace provenance/on-disk SHA-256 tamper auditing & unpinned-remote
  confirmation gate (`src/extensions/marketplace.rs`, `src/ui/marketplace.rs`),
  and strict LRCLIB `Retry-After` & custom-URL DNS SSRF enforcement
  (`src/lyrics_engine/providers.rs`).
  Keep `src/settings.rs` untouched (checked by
  `.github/scripts/check-new-settings.py --base main`), never incorporate
  AGPL-3.0 or unlicensed code/assets, and route any GUI tests/benchmarks on
  multi-monitor workstations strictly to the secondary monitor (`SW_SHOWNOACTIVATE`)
  so the user's primary display is never disturbed.

