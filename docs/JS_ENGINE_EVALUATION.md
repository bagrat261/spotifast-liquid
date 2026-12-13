# Embedded JavaScript Engine Evaluation (Step 3)

## Requirements for Spotifast's Extension Host

To host unmodified Spicetify extensions while preserving Spotifast's native performance and security posture, the embedded JavaScript engine must satisfy:

1. **Minimal binary & RAM footprint**: Keep Spotifast's binary compact and idle RAM near unmodified baseline (~113 MiB), with < 1 MiB per loaded extension.
2. **Hard, enforceable resource limits**: Built-in heap memory cap (`set_memory_limit`), call stack cap (`set_max_stack_size`), and synchronous CPU execution timeout (`set_interrupt_handler`) to stop runaway `while(true){}` or allocation-bomb scripts without hanging or crashing the host.
3. **Zero ambient authority**: No default OS/filesystem/shell/network modules; only explicitly bridged `Spicetify.*` and safe Web globals.
4. **Modern ECMAScript conformance**: ES2020–ES2023 (`async`/`await`, `Promise`, optional chaining `?.`, nullish coalescing `??`, `class`, `Map`/`Set`, `Proxy`) as emitted by `spicetify-creator` / esbuild / TypeScript.
5. **Cross-platform & upstream-compatible packaging**: Available directly on `crates.io` (passing `.github/scripts/check-dependency-sources.py`) and compiling cleanly on Linux, macOS, and Windows without V8's multi-gigabyte build system.

## Candidate Comparison

| Criterion | `rquickjs` v0.15 (QuickJS-NG) | `boa_engine` (Pure Rust) | `deno_core` / `v8` | Wasm-hosted QuickJS (`wasmtime`) |
|---|---|---|---|---|
| **Implementation** | C (`quickjs-ng`) via `rquickjs-sys` | 100% Pure Rust (`boa_gc`) | C++ V8 + Chromium GN | Rust Wasm JIT + QuickJS `.wasm` |
| **Binary Size Overhead** | **+1.62 MiB measured** (`+1,695,232` bytes) | ~4–7 MiB | **~35–55 MiB** | ~12–20 MiB |
| **Per-Runtime Idle Heap** | **`~505.6 KiB` measured avg** (`492–572 KiB`) | ~1–3 MiB | ~15–30 MiB | ~2–4 MiB |
| **Cold Runtime Startup** | **< 2 ms** | ~5–15 ms | ~25–60 ms | ~10–30 ms |
| **Hard Heap Limit API** | **Yes (`Runtime::set_memory_limit`)** | No built-in hard cap | Isolate heap limit (OOM aborts unless careful) | Linear memory page cap |
| **Sync Execution Timeout** | **Yes (`Runtime::set_interrupt_handler`)** | Loop/instruction hooks (experimental) | `terminate_execution` (separate thread) | Fuel / epoch interruption |
| **Stack Limit API** | **Yes (`Runtime::set_max_stack_size`)** | Rust stack / recursion depth limit | V8 stack limit | Wasm stack limit |
| **Per-Runtime Memory Telemetry** | **Yes (`Runtime::memory_usage()`)** | Limited | Heap statistics | Linear memory pages |
| **ES2023 Conformance** | **Very high (QuickJS-NG)** | High (Test262 ~90%+) | Near-100% | Very high |
| **Rust `crates.io` Integration** | Direct (`rquickjs = "0.15"`, MIT) | Direct (MIT/Apache-2.0) | Prebuilt V8 downloads (`librusty_v8`) | Direct (Apache-2.0) |

## Architectural Decision: `rquickjs` (QuickJS-NG) with Per-Extension Isolation

We selected **`rquickjs` (`0.15.0`, MIT)** using QuickJS's default C allocator (explicitly **not** enabling the `rust-alloc` Cargo feature, because `rust-alloc` bypasses QuickJS's internal allocation tracker and turns `Runtime::set_memory_limit` into a no-op).

### Why Per-Extension `rquickjs::Runtime` Beats a Single Shared Runtime

Each enabled extension runs in its own `rquickjs::Runtime` + `Context` hosted on a single dedicated background OS thread (`spotifast-ext-host`):

- **True fault isolation**: An OOM bomb or infinite loop in Extension A terminates only Extension A; sibling extensions continue receiving `Player` events and handling UI callbacks uninterrupted.
- **Per-extension memory accounting**: `Runtime::memory_usage()` reports exact C-heap bytes (`malloc_size`) per extension directly inside Spotifast's native Extensions Manager dialog.
- **Deterministic teardown**: Disabling or reloading an extension drops its `rquickjs::Runtime`, immediately returning 100% of its JS heap to the OS without waiting for cross-extension GC cycles.
- **Zero UI-thread blocking**: The `egui` render loop never enters QuickJS or acquires a lock held during JS execution; it reads immutable `Arc<ExtensionUiSnapshot>` updates published asynchronously from `spotifast-ext-host`.
