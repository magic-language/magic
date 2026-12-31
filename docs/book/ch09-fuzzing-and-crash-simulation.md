# Chapter 9: Fuzzing & Crash Simulation

Formal proofs nail down pure integer math, while real software also deals with messy strings, checksums, network drops, and competing actors. Magic builds two industrial-grade testing tools right into the compiler: **property fuzzing (`fuzz`)** and **deterministic crash simulation (`magic sim`)**.

## Built-In `fuzz` Blocks with Automatic Shrinking

A `test` checks one example you typed by hand. A `fuzz` block states a rule that should hold for **any** input, and Magic throws hundreds of generated inputs at it:

```magic
fn hash_step(acc: u64, byte_val: u64) -> u64 {
    let prime: u64 = 1099511628211
    return wrapping_mul(acc ^ byte_val, prime)
}

fuzz "wrapping_add is commutative"(a: i64 in -1000000..1000000, b: i64 in -1000000..1000000) {
    assert wrapping_add(a, b) == wrapping_add(b, a)
}

fuzz "hash_step is deterministic"(seed: i64 in 0..100000, b: i64 in 0..255) {
    let h1 = hash_step(u64(seed), u64(b))
    let h2 = hash_step(u64(seed), u64(b))
    assert h1 == h2
}
```

Run tests and fuzzers with a fixed seed so failures are always reproducible:

```sh
magic test app.mg --seed 42 --fuzz-runs 500
```

When a `fuzz` block fails, Magic does not dump a giant random number like `-847192`. It **automatically shrinks** the failing inputs toward the smallest counterexample (like `a = 0, b = -1`) and prints the exact `--seed` command to replay the bug.

Notice `wrapping_mul` and `wrapping_add` above: normal `+` and `*` trap on overflow, while wrapping helpers plus bitwise `^`, `<<`, and `>>` give bit-identical hashes across VM, Native, and WebAssembly.

## TigerBeetle-Style Crash Simulation (`magic sim`)

Distributed bugs rarely show up on your laptop. They appear at 3 AM when Actor 1 writes, a packet drops, the clock jumps, and Actor 2 overwrites stale state.

`magic sim` puts a whole multi-actor world inside a deterministic box. You write three pure functions:

1. **`sim_init(actors: i64) -> State`**  -  creates the starting world for `actors` clients.
2. **`sim_step(state: State, actor: i64, action: i64, clock_ms: i64, drop_net: bool) -> State`**  -  applies one random action by one actor, with a simulated clock and fault injection (`drop_net`).
3. **`sim_invariant(state: State) -> bool`**  -  checks the laws that must **never** break (no lost updates, conserved money, monotonic versions).

Here is a minimal optimistic-versioning simulator:

```magic
struct World {
    version: i64
    commits: i64
    dropped: i64
    actors: i64
    client_ver: [i64]
}

fn sim_init(actors: i64) -> World {
    let mut vers: [i64] = []
    for _ in 0..actors {
        vers.push(1)
    }
    return World(version: 1, commits: 0, dropped: 0, actors: actors, client_ver: vers)
}

fn sim_step(state: World, actor: i64, action: i64, clock_ms: i64, drop_net: bool) -> World {
    let mut w = state
    if actor < 0 or actor >= w.actors {
        return w
    }
    if drop_net {
        w.dropped += 1
        return w
    }
    let op = action % 2
    if op == 0 {
        if w.client_ver[actor] == w.version {
            w.version += 1
            w.commits += 1
            w.client_ver[actor] = w.version
        }
    } else {
        w.client_ver[actor] = w.version
    }
    return w
}

fn sim_invariant(w: World) -> bool {
    if w.version != 1 + w.commits {
        return false
    }
    for i in 0..w.actors {
        if w.client_ver[i] < 1 or w.client_ver[i] > w.version {
            return false
        }
    }
    return true
}

test "single manual simulation step preserves invariant" {
    let mut w = sim_init(3)
    w = sim_step(w, 0, 0, 1000, false)
    w = sim_step(w, 1, 0, 1010, true)
    assert sim_invariant(w)
    assert w.commits == 1
    assert w.dropped == 1
}
```

Run thousands of fault-injected timelines in milliseconds:

```sh
magic sim world.mg --seed 1 --runs 200 --steps 80 --actors 3
```

Because the simulator runs on one deterministic seed, any invariant failure replays the exact sequence of actors, timestamps, and dropped packets on every machine  -  zero flaky tests, zero heisenbugs.

The [write-ahead log](../../examples/crash_safe_wal.mg) tests a concrete
recovery boundary by appending a torn record to a synced log. Replay validates
checksums on complete records and rewrites only the valid prefix. This
fixture exercises file recovery directly. Use `magic sim` for code written
against the state-machine simulation interface.

Next: [Chapter 10: Building Real Apps](ch10-building-real-apps.md).
