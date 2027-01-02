<p align="left">
  <img src="assets/magic-icon.svg" alt="Magic (.mg) Owl-M" width="76" height="76" />
  &nbsp;&nbsp;
  <img src="assets/magic-mascot.svg" alt="Magic (.mg) Owl Mascot" width="84" height="84" />
</p>

# Magic (`.mg`)

Magic v0.6.0 is a small, statically typed language with explicit capabilities, safe portable SIMD, scoped lexical arenas, multi-core work-stealing execution, fast large-codebase type/alias checking and parallel sharded dev/release builds, and fast parallel Z3 proofs with site-specific check elision in release builds. Run and test Magic programs on the included VM, or compile them to native executables or WebAssembly.

[Read the docs](docs/README.md) · [Read the spec](spec.md) · [Browse the examples](examples/) · [See checked benchmarks](https://github.com/magic-language/benchmarks)

## Quickstart

From a checkout, build the compiler with a Rust toolchain that supports the 2024 edition. Cargo can build Magic offline.

```sh
cargo build --release --locked --offline
export PATH="$PWD/target/release:$PATH"
magic --version
```

The [installer](scripts/install.sh) also supports prebuilt releases for Apple Silicon macOS, Linux x86-64 and Linux ARM64 when release archives are available. Run `sh scripts/install.sh --from-source` from the checkout to install to `~/.magic/bin`, then add that directory to your `PATH`.

Create a starter project from the checkout. Put Z3 on `PATH` for the generated program's contract proofs, or install Magic with a bundled Z3. The native build also needs Clang and a linker with LTO support.

```sh
magic init hello
cd hello
magic check main.mg
magic test main.mg
magic run main.mg
magic build --release main.mg -o hello
magic build --wasm main.mg -o hello.wasm
cd ..
```

The [Magic Book](docs/book/README.md) walks through a first project. The [VS Code extension](editors/vscode-magic/) connects to `magic lsp` for diagnostics, hover information, navigation and formatting. Missing test capabilities point to the test's `with` clause. A linear value from another module can be returned or moved into one of that module's exported consuming functions.

## Run the examples

Run any of these directly from the checkout with `magic run examples/<name>.mg`.
The network examples bind loopback on an ephemeral port. The WAL uses the system
temporary directory (`TMPDIR` when set) and removes its test file.

| Example | What it demonstrates |
| --- | --- |
| [HTTP service](examples/http_service.mg) | HTTP/1.1 JSON responses, per-listener limits, keep-alive, request context and graceful shutdown |
| [Verified ledger](examples/verified_ledger.mg) | Equal debit and credit entries, balance conservation and non-negativity proved by Z3 |
| [Linear resources](examples/linear_resources.mg) | A real listener closes on success and early return through `scoped let` and `drop` |
| [Concurrent fetcher](examples/concurrent_fetcher.mg) | Scoped tasks, channel fan-in, inherited deadlines and cancellation against a loopback stub |
| [Crash-safe WAL](examples/crash_safe_wal.mg) | Checksummed appends, durable writes, torn-tail repair and `Map.reserve` during replay |
| [Log analyzer CLI](examples/log_analyzer_cli.mg) | Zero-copy record parsing with `BytesView` and `StrView`, streaming input, inline counters and read-only parameters |
| [Sandboxed plugin](examples/sandboxed_plugin.mg) | Pure routing policy with an explicit `io` boundary in the runner |
| [Effect handlers](examples/effect_handlers.mg) | The same lease policy uses a system clock or a deterministic test clock through static effect dispatch |

```sh
magic check --no-cache examples/verified_ledger.mg
magic test examples/sandboxed_plugin.mg
printf 'WARN queue depth\nERROR upstream timeout\n' | magic run examples/log_analyzer_cli.mg -- --stdin
magic isolate examples/sandboxed_plugin.mg --allow io --fuel 100000 --mem-kb 64
magic build --wasm examples/sandboxed_plugin.mg -o target/plugin.wasm
```

## Language and runtime

- `BytesView` and `StrView` borrow existing storage and create subviews without
  copying. Use `to_owned()` to keep data independently of its backing storage.
  `readonly` blocks mutation through a parameter. `noalias readonly` and
  `noalias mut` require the backing storage to be disjoint from other arguments
  and lower to C11 `restrict` pointers in native builds.
- `value struct` and fixed arrays `[T; N]` store eligible fields inline and copy by
  value. Scoped lexical arenas (`arena { ... }`) allocate typed `ArenaRef<T>`
  handles via `arena.alloc(value)` (with nullable pointer representation for
  `Option<ArenaRef<T>>`) and bounded `arena.list(cap)` storage with
  compile-time escape rejection (`arena_escape`) and O(1) bulk reset on scope
  exit, alongside generational `Pool<T>` handles that detect stale IDs.
- Safe portable SIMD (`u8x16`, `u8x32`, `i64x4`, `f32x4`, `f32x8`, `f64x2`,
  explicit `fma`, and typed masks `Mask<N>`) provides checked unaligned
  loads/stores, lane reductions, and Clang `ext_vector_type` codegen in native
  builds with identical IEEE-754 semantics across VM, native dev, native
  release, and WebAssembly.
- `linear struct` requires every path to transfer or consume the resource exactly
  once. `scoped let` runs the type's `drop` on normal scope exit and early return.
- Built-in capabilities such as `io`, `fs`, `net` and `clock` are explicit in
  `needs { ... }`. User-defined `effect` operations are resolved through
  `impl Effect for Provider` and `handle Effect with provider` without runtime
  handler lookup or virtual dispatch.
- `requires`, `ensures` and loop invariants express properties checked by Z3
  (covering exact signed/unsigned bit-width semantics, narrowing casts, UTF-8
  byte lengths, `old(...)` snapshots, struct invariants including JSON decoding,
  `for item in xs` loops, `arena.list(cap)` bounds, and `Option`/`Result`
  refinement) with pooled theory-selected Z3 sessions and a linear-time
  pre-discharge pass. In `magic build --release`, Z3 proof facts can elide
  proved bounds and arithmetic checks at specific sites while keeping runtime
  entry preconditions, dev checks, and unproved-site checks intact.
  `magic test` runs unit and fuzz tests. `magic sim` explores deterministic schedules.
- VM and native builds share the same TCP API and HTTP supports lossless binary
  bodies, incremental binary streaming (`http_stream_write_bytes`), and live
  socket takeover (`http.upgrade`) alongside text and JSON. `http.ServerConfig`
  sets listener limits, and `Context` carries cancellation and deadlines to
  tasks, channels, network waits, and subprocesses (`proc.exec_run_ctx`).
- Both the VM and native runtimes scale across available CPU cores (up to 256,
  respecting Linux CPU affinity and `MAGIC_THREADS`) with per-worker sharded
  `epoll`/`kqueue` HTTP listeners and an unboxed VM fast path covering `i64`,
  `u8`, and `bool` loops, division/modulo, wrapping arithmetic, and arena lists.
- Native runtime parsing and cryptography are backed by pinned, permissive-licensed
  C libraries compiled on demand as cached object files (and never linked into
  programs that do not use them): `yyjson 0.13.0` (RFC 8259 JSON), `picohttpparser`
  (HTTP/1.1 framing), `Monocypher 4.0.3` (Ed25519, SHA-512, Argon2id, constant-time
  verification and wiping), and `BearSSL 0.6` (SHA-256 and HMAC-SHA256). See
  [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
- The embedded standard library covers URL and cookie handling (`std/url`),
  request dispatch (`std/router`), WebSocket handshakes and frames (`std/ws`),
  UUIDv7 (`std/uuid`), RFC 3339 timestamps (`std/datetime`), `fs.mtime_ms`,
  and native SHA-512 and Argon2id in `std/crypto`.

See the [standard library](docs/stdlib.md) for target support and the
[Wasm host guide](docs/wasm-host.md) for explicit host grants.

## Develop and verify

```sh
cargo test --offline --locked
RUSTFLAGS="-D warnings" cargo check --offline --locked --tests
rustup target add wasm32-unknown-unknown
RUSTFLAGS="-D warnings" cargo check --offline --locked --target wasm32-unknown-unknown --lib
```

The Rust integration tests use Z3, Clang with LTO, OpenSSL, Python and Node.js
to exercise the compiler and generated programs. On Linux, `./scripts/e2e.sh`
runs the extended CLI and runtime suite. Set `WASMTIME_DIR` to exercise the
standalone Wasmtime host. The native layout tests check outputs, binary size and
memory use by default. On a dedicated benchmark host, set `MAGIC_BENCH_STRICT=1` (and `MAGIC_REQUIRE_CPYTHON_WIN=1`
for VM benchmarks) and run `cargo test --release --offline --locked --test value_layout_and_rust_bench --test perf_vs_rust_and_vm --test multicore_http_and_cpu --test v040_portable_simd --test v040_scoped_arenas --test v040_z3_elision --test v050_z3_speed_and_coverage --test v050_c_parity_types_and_codegen --test v050_vm_unboxed_fastpath -- --test-threads=1`
to enforce the Magic-to-Rust, Magic-to-C, VM-to-CPython, SIMD, arena, Z3 speed and elision, C-parity codegen, and multi-core HTTP/CPU timing thresholds.
The [benchmark repository](https://github.com/magic-language/benchmarks)
contains the cross-language workloads and measurement tools.

## Security and license

Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).
Magic is available under either the [MIT license](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE). Vendored native runtime libraries are
documented in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
