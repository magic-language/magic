# Chapter 6: Capabilities & Sandboxing

In most languages, any helper function buried ten libraries deep can quietly read `~/.ssh/id_rsa`, open a network socket, or overwrite a file on disk. You only find out after the damage is done.

In Magic, **every function is pure by default**. Think of `needs { ... }` as a security badge at a building entrance: if a function does not wear the badge in its signature, the compiler will not let it through the door.

## Built-in Capabilities

Built-in host operations declare the capabilities they need.

| Capability | What It Unlocks | Allowed in Wasm? |
| --- | --- | --- |
| `io` | `print`, `eprint`, `args`, `read_stdin`, `exit` | Optional (host must grant) |
| `fs` | Reading, writing, syncing, and renaming files | Never (compile-time error) |
| `net` | HTTP/1.1 server & client, TCP sockets | Never (compile-time error) |
| `clock` | `now_ms`, `clock_us`, `advance_clock` | No |
| `async` | `scope { spawn ... }` and `chan<T>` | No |
| `par` | `parallel_map`, `parallel_sum` | No |
| `env` | Environment variables | No |
| `rand` | Operating-system randomness | No |
| `exec` | Starting and waiting for subprocesses | No |
| `ffi` | Calling native C functions | No |

If function `A` calls function `B` and `B` needs `fs`, then `A` must also declare `needs { fs }`. Capabilities bubble all the way up to `main`, so one glance at any signature tells you the exact blast radius of calling it.

## Pure Core, Thin Effect Shell

The best way to structure Magic code is to keep your business logic pure (zero `needs`) and push `io`, `fs`, `net`, and `clock` to thin edge functions:

```magic
fn apply_fee(cents: i64, fee_bps: i64) -> i64 {
    return cents - cents * fee_bps / 10000
}

fn format_receipt(cents: i64, fee_bps: i64) -> str needs { clock } {
    let net = apply_fee(cents, fee_bps)
    let ts = now_ms()
    return f"ts={ts} net={net}"
}

test "pure math and deterministic fake clock" with fake_clock(1700000000000) {
    assert apply_fee(10000, 250) == 9750
    let first = format_receipt(10000, 250)
    advance_clock(500)
    let second = format_receipt(10000, 250)
    assert first == "ts=1700000000000 net=9750"
    assert second == "ts=1700000000500 net=9750"
}
```

Look at that `test` block: because time is a capability (`clock`), `with fake_clock(...)` lets you freeze and step the clock deterministically with zero mocks or monkey-patching.

## Sneaking a Side Effect Fails at Compile Time

Try reading a file inside a function that claims to be pure:

```magic-fail
fn compute_tax(cents: i64) -> i64 {
    let _ = fs_read_text("/etc/passwd")
    return cents * 10 / 100
}
```

`magic check` stops you immediately with `[missing_capability]`: `` calling `fs_read_text` requires `needs { fs }` ``. A third-party package cannot secretly exfiltrate data unless you explicitly wire `fs` and `net` into its call chain.

## Sandboxing Untrusted Code with `magic isolate`

`magic isolate` runs a `.mg` file on the VM with three controls:

```sh
magic isolate plugin.mg --fuel 100000 --mem-kb 64 --allow io --json
```

1. **Capability allowlist (`--allow`):** Defaults to **pure only**. Any function or method requesting an unapproved capability is rejected before a single instruction runs (`[sandbox_capability_denied]`).
2. **Memory cap (`--mem-kb`):** Bounds arena, slice, pool, and tracked heap allocations (`[arena_oom]`).
3. **Fuel budget (`--fuel`):** Caps total VM instructions so infinite loops stop cleanly (`[fuel_exhausted]`).

## Hard Capability Locks in WebAssembly

When you ship untrusted modules to a server or browser, compile them to WebAssembly with hard resource limits baked into the binary:

```sh
magic build --wasm --fuel 500000 --mem-pages 32 plugin.mg -o plugin.wasm
```

- Any code touching `needs { fs }` or `needs { net }` fails at **build time** with `[wasm_capability_denied]`.
- Pure modules compile to **zero-import** WebAssembly  -  they cannot call out to the host at all.
- `--mem-pages 32` caps linear memory at `32 * 64 KiB = 2 MiB`.
- `--fuel 500000` injects deterministic fuel metering (counted loops hoist fuel checks so hot loops stay fast).

The [sandboxed plugin](../../examples/sandboxed_plugin.mg) keeps its routing
decision pure and grants only `io` to the runner. The Wasm build requires an
output grant at instantiation. Use the [security model](../../SECURITY.md)
when compiling and running code from an untrusted source.

Next: [Chapter 7: Traits & Generics](ch07-traits-and-generics.md).
