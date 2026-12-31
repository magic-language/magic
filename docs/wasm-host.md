# Calling the host from Magic

[The routing plugin](../examples/sandboxed_plugin.mg) evaluates a pure priority rule. `main` declares `needs { io }` and prints the selected priority once.

```text
routing priority=1
```

## Linking

The compiler checks the enclosing function and every caller. Missing capabilities give `[missing_capability]`. The module exports an immutable i32 marker named `magic.needs.<capability>` for each capability declared by the Wasm entry `main`. Declaring a capability alone adds no imports.

A host running `main` must check **all** imports before instantiation, including those used only by other exports. Require the exact name and signature, a matching declaration and an independent host grant. Reject unknown imports and denied capabilities. A module can supply its own markers, so a declaration alone never authorizes access.

## Call 1 emits one line

`print` joins its arguments with one space and sends UTF-8 bytes to import `"1"` in module `"magic.v1"`. The number identifies the operation at link time. The signature is `(request: i64, reply: i64) -> i32`.

Each argument describes a byte range in the exported memory. The low 32 bits are the unsigned offset and the high 32 bits are the unsigned length. The host checks both against the current memory size before reading. The reply range describes space for response bytes and the result is their length. Call 1 takes a zero reply range and returns zero. Any other result traps. The host appends a single newline, including for an empty request. Embedded zeros are data.

The existing `env.host_log(i64)` import is a compatibility entry for `host_log`. A host accepting it applies the same `io` checks, converts the signed number to decimal bytes and routes them to call 1. All outside effects belong in the same handler, taking a number and request bytes and returning response bytes. There is no clock, random input, filesystem or network import in this program.

## Command-line calls

All five operations use the same numbered import signature. Only the imports used by the emitted functions are linked. The local host requires the `magic.needs.io` marker and an explicit `--allow io` for each one.

| Number | Request | Reply |
| --- | --- | --- |
| `1` | One line for stdout | Empty. Return zero. |
| `2` | One line for stderr | Empty. Return zero on success. |
| `3` | Empty | Remaining stdin as UTF-8 bytes |
| `4` | Empty | Each UTF-8 argument followed by one zero byte, in order |
| `5` | One byte containing the exit status | Empty. End the current invocation. |

For input, pass a zero reply range to query the number of bytes. If positive, allocate that many bytes and repeat the call with the destination range. The host validates the range and returns the byte count. A return value of `-1` reports invalid UTF-8 and `-2` means unavailable. Reading stdin consumes it. Reading arguments takes a fresh snapshot. A zero-length argument list and a single empty argument are distinct. No operation gives a guest a file descriptor.

See [Command Line & Standard I/O](stdlib.md) for the guest-side API.

The runner stages up to 16 MiB of stdin before execution only when `--stdin` is supplied. Use it with a finite pipe. Waiting for EOF is outside the guest execution timer. The host accepts up to 16 MiB of argument bytes after `--`. Each invocation in a batch gets the same initial inputs and independent read state.

## Run locally with Wasmtime

The host is a separate C++20 executable. It uses the [Wasmtime C/C++ API](https://docs.wasmtime.dev/c-api/). Building the Magic compiler still needs only Rust and its standard library.

Extract the [Wasmtime C API release archive](https://github.com/bytecodealliance/wasmtime/releases)
for your system. Set `WASMTIME_DIR` to the extracted directory that contains
`include/` and `lib/`.

```bash
export WASMTIME_DIR=/path/to/wasmtime-c-api
cargo build --release
make -C host
target/release/magic build --wasm --mem-pages 1 examples/sandboxed_plugin.mg -o target/plugin.wasm
target/magic-host --allow io --mem-pages 1 target/plugin.wasm
./scripts/e2e.sh
```

The suite includes the Wasmtime contract tests when `WASMTIME_DIR` is set and reports a skip otherwise. No build step downloads an engine.

## What the host enforces

Pass one or more Wasm files after the flags. Each file gets a fresh store, instance, memory, deadline and output buffer. The engine is shared. The host invokes the no-argument `main` export and writes only its captured output. A failed run discards its output, reports an error on stderr and allows the next file to run. An explicit guest exit keeps its output and lets the next file run. The process returns the first nonzero guest status, or zero if none. A runtime failure overrides that status with 1. An invalid host command line returns 2.

| Flag | Default | Scope |
| --- | --- | --- |
| `--allow io` | No grants | Permits the declared command-line operations. No WASI imports are linked. |
| `--stdin` | Withheld | Read a finite input stream before execution and supply it to each invocation. |
| `--mem-pages N` | 64 | One linear memory, in 65,536-byte pages. A module with a larger initial memory is refused. |
| `--time-ms N` | 100 | Wall time for instantiation and execution. A timer advances the engine epoch to interrupt guest code. |
| `--output-bytes N` | 65,536 | All stdout and stderr lines together, including the UTF-8 bytes and each trailing newline. |

For small budgets, build with the same `--mem-pages` as the host. The heap grows memory to the module's configured maximum on first use. A Magic allocation failure sets `magic.oom` immediately before trapping. This flag is a diagnostic hint. Wasmtime's store limiter enforces the memory budget independently.

This is a local demonstration for reviewed programs. The host accepts binaries up to 4 MiB. Reading, validation and compilation happen before the execution deadline. The page limit covers guest linear memory. The engine, compiler and host have their own memory costs. Running strangers' programs requires separate review and process-level isolation.
