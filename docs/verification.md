# Verification, Fuzzing, Simulation & Sandboxing

Magic lets you layer assurance progressively: start with fast unit tests, add Z3 formal proofs on critical invariants, fuzz edge cases with shrinking, deterministically stress concurrency with `magic sim`, and ship untrusted workloads in capability-sandboxed WebAssembly.

Run the [verified ledger](../examples/verified_ledger.mg) for an uncached proof of balance conservation. The [WAL example](../examples/crash_safe_wal.mg) exercises recovery from a torn file record.

## 1. Z3 Formal Verification (`requires`, `ensures`, `invariant`, `old`, `forall`/`exists`)

Place `requires` and `ensures` clauses at the top of a function body, `invariant` clauses inside `struct` definitions or at the top of `while` / `for i in lo..hi` loops. Inside `ensures`, `result` refers to the return value, `mut` parameters refer to their post-state, and `old(expr)` evaluates against the function's entry pre-state. Bounded quantifiers `forall i in lo..hi { cond }` and `exists i in lo..hi { cond }` (or inclusive `lo..=hi`) work in contracts and runtime assertions.

```magic
struct Account {
    balance: i64
    invariant balance >= 0
}

fn debit(mut a: Account, amt: i64) -> Result<i64, i64> {
    requires amt > 0
    ensures result.is_ok() => a.balance == old(a.balance) - amt
    ensures result.is_err() => a.balance == old(a.balance)
    if a.balance < amt {
        return Err(1)
    }
    a.balance -= amt
    return Ok(a.balance)
}

fn zero_fill(mut xs: [i64]) {
    ensures xs.len() == old(xs.len())
    ensures forall k in 0..xs.len() { xs[k] == 0 }
    for i in 0..xs.len() {
        invariant forall k in 0..i { xs[k] == 0 }
        xs[i] = 0
    }
}
```

Run verification with:

```sh
magic check app.mg --no-cache --json
magic inspect app.mg
```

- **What Z3 checks:** postconditions (`ensures` with `old(...)` scoped to entry state across calls, quantifiers, match arms, and loop invariants), callee preconditions (`requires`), assertions, `struct` invariants across construction, field writes, and `mut` return paths, `while` / `for` loop invariants (and unrolling for small constant ranges `<= 16`), slice `[T]` bounds, aliasing, slicing, and SMT array updates (`.len()`, `xs[i]`, `xs[i] = v`, `.push(v)`), UTF-8 string byte lengths and slices, bounded quantifiers (`forall` / `exists`), enums/`Option`/`Result`/`match`/`?`/`.unwrap_or`, tuples, bitwise `& | ^ << >>` (including width-specific shift-range checks and truncation-toward-zero division/remainder), `wrapping_add/sub/mul`, exact integer overflow bounds across all 8 integer types (`i8`..`u64`), division/remainder by zero and `MIN / -1`, and narrowing/widening cast ranges.
- **Timeouts & caching:** Per-obligation Z3 timeout defaults to `5000` ms (override via `MAGIC_Z3_TIMEOUT_MS`). Verified functions are cached by content hash + compiler version in `~/.cache/magic/proofs.cache`. Pass `--no-cache` to force fresh solver runs. Programs without contracts or struct invariants do not require `z3` on `PATH`.
- **Counterexamples:** When a proof fails, `magic check` prints a concrete failing input assignment using readable source names (including locals, slice lengths, and loop indices) so you can see the exact bug immediately.
- **Sound gradual verification boundary & site-specific elision:** Function preconditions (`requires`, including bounded `forall`/`exists`) and `struct` invariants are enforced at runtime across VM, `--dev`, `--release`, and `--wasm`, so unverified callers in any file can never silently violate a verified contract. In `magic build --release`, individual bounds and arithmetic checks proved UNSAT in a fresh verification run may be elided at those exact sites (never for unproved sites, never when an index expression can mutate, and never in `--dev` or without Z3).

## 2. Deterministic Unit Tests & Property Fuzzing (`test`, `fuzz`)

Tests run on the VM with deterministic capability providers (`fake_clock(start_ms)`, `capture_io`, `fs`, `async`, `par`). `?` works directly inside `test` blocks  -  any `Err(e)` or `None` fails the test with the error value.

```magic
test "deterministic clock" with fake_clock(1000) {
    assert now_ms() == 1000
    advance_clock(250)
    assert now_ms() == 1250
}

fuzz "wrapping_add is commutative"(a: i64 in -1000000..1000000, b: i64 in -1000000..1000000) {
    assert wrapping_add(a, b) == wrapping_add(b, a)
}
```

Run tests and fuzzers with:

```sh
magic test app.mg --seed 42 --fuzz-runs 500
```

When a `fuzz` block fails, Magic automatically shrinks the failing inputs toward minimal counterexamples and prints an exact replay command.

## 3. Deterministic State-Machine Simulation (`magic sim`)

Distributed protocols and actor state machines written with `sim_init`, `sim_step`, and `sim_invariant` (plus optional `sim_actions`) can be explored under seeded randomized schedules and fault injection via `magic sim`:

```sh
magic sim app.mg --seed 1 --runs 200 --steps 40 --actors 3
```

The single-threaded simulation harness varies actor ordering, action selection, virtual time, and simulated packet drops. Use `--seed` to reproduce a simulated schedule. `magic sim` explores explicit state-machine models. Runtime scheduling for `scope { spawn ... }` is described in the [concurrency reference](stdlib.md#structured-concurrency-and-cancellation).

## 4. VM Resource Isolation (`magic isolate`)

Run untrusted or budget-constrained programs with explicit capability allowlists, tracked memory limits, and instruction fuel caps:

```sh
magic isolate untrusted.mg --fuel 100000 --mem-kb 64 --allow io --json
```

- **Capability gate:** Any function or `impl` method needing a capability outside `--allow` (default: pure only) is rejected before execution with `[sandbox_capability_denied]`.
- **Memory cap (`--mem-kb`):** Caps arena, slice, pool, and tracked heap allocations (`[arena_oom]`).
- **Fuel budget (`--fuel`):** Caps VM instructions (`[fuel_exhausted]`).

## 5. WebAssembly Capability Sandboxing (`magic build --wasm`)

Compile pure or `io`-only modules to standalone, zero-import (for pure code) WebAssembly 1.0 binaries with hard memory limits and deterministic fuel metering:

```sh
magic build --wasm --fuel 500000 --mem-pages 32 app.mg -o app.wasm
```

- **Compile-time `fs` denial:** Any module requiring `needs { fs }` is rejected at build time with `[wasm_capability_denied]`.
- **Hard memory ceiling (`--mem-pages P`):** Linear memory cannot grow past `P * 64 KiB`; out-of-memory allocations trap cleanly and set the `magic.oom` diagnostic global.
- **Deterministic fuel (`--fuel N`):** Exports `magic_set_fuel(i64)` and `magic_get_fuel() -> i64`, charging function calls, allocations, and loop iterations (with hoisted bulk charging on counted loops).
- **Non-ABI export reporting:** Public functions whose signatures use composite types outside the scalar Wasm ABI are kept internal and reported explicitly in build output (`note: skipped non-ABI exports: ...`). Mark internal helpers `priv fn` to omit them intentionally.
- **Host integration:** See [Wasm Host ABI](wasm-host.md) for running compiled `.wasm` modules under Wasmtime with wall-clock timeouts and output caps.
