# Chapter 8: Formal Verification with Z3

Unit tests check 5 inputs you thought of. Fuzzing checks 1,000 random inputs. **Z3 checks all 18,446,744,073,709,551,616 possible 64-bit integers at once  -  before your program ever runs.**

Think of Z3 as a relentless math detective. Instead of running your function one input at a time, Magic translates your function into algebra and asks Z3: *"Can you find ANY input that breaks my rules, overflows an integer, or divides by zero?"*

If Z3 proves no such input exists, your contract holds for every input in the universe. If a bug exists, Z3 hands you the exact failing numbers on a silver platter.

## `requires` and `ensures`

Put contracts at the top of a function body:

- **`requires <cond>`** states what the caller must guarantee before calling.
- **`ensures <cond>`** states what the function promises about `result` (its return value).

```magic
fn withdraw(balance: u64, amount: u64) -> u64 {
    requires amount <= balance
    ensures result + amount == balance
    return balance - amount
}

fn clamp_nonneg(x: i64) -> i64 {
    ensures result >= 0
    return if x < 0 { 0 } else { x }
}

test "proved functions run like normal code" {
    assert withdraw(100, 35) == 65
    assert clamp_nonneg(-99) == 0
    assert clamp_nonneg(42) == 42
}
```

When you run `magic check`, Z3 checks both `withdraw` and `clamp_nonneg` automatically:
- No underflow on `balance - amount` because `amount <= balance`.
- `result + amount == balance` holds for every valid `u64` pair.
- `clamp_nonneg` never returns a negative number, even for `i64` min (`-9223372036854775808`).

## Proving Loops with `invariant`

Loops can run ten times or ten thousand times, so Z3 cannot unroll them by hand. You help it with `invariant`  -  a fact that is true right before the loop starts and stays true after every single turn:

```magic
fn sum_to(n: i64) -> i64 {
    requires n >= 0
    requires n <= 10000
    ensures result >= 0
    let mut i: i64 = 0
    let mut total: i64 = 0
    while i < n {
        invariant i >= 0
        invariant i <= n
        invariant total >= 0
        invariant total <= i * n
        i += 1
        total += i
    }
    return total
}

test "verified loop sum" {
    assert sum_to(0) == 0
    assert sum_to(10) == 55
}
```

Notice `requires n <= 10000` and `invariant total <= i * n`. Those bounds tell Z3 that `total += i` can never overflow `i64`, even at the maximum allowed `n`.

## Reading a Real Counterexample

Watch what happens when we write a buggy discount function that forgets a boundary check:

```magic-fail
fn apply_discount(price: i64, off: i64) -> i64 {
    requires price >= 0
    requires price <= 1000000
    requires off >= 0
    ensures result >= 0
    return price - off
}
```

Run `magic check --no-cache` on that file. Z3 instantly breaks it and prints a concrete counterexample:

```text
PROOF FAILED in `apply_discount`: ensures at line 5: (result >= 0) (z3: sat)
  counterexample: price=0, off=9223372036854775807
```

You do not have to guess why a proof failed; Z3 hands you the exact numbers that beat your code.

Fix it by adding `requires off <= price` (or clamping at `0`), re-run `magic check`, and the proof turns green.

## Inspecting Proofs & Caching

Use `magic inspect` to audit every function in a file  -  its signature, capabilities, contracts, and proof status:

```sh
magic check app.mg --no-cache
magic inspect app.mg
```

- Verified functions are cached by content hash in `~/.cache/magic/proofs.cache`, so unchanged proofs take milliseconds. Pass `--no-cache` in CI or when testing fresh solver runs.
- Files without contracts do not need Z3 installed at all.
- Defense in depth: `requires` checks still guard callers at runtime, so bad external inputs cannot slip past a contract boundary.

## When to Prove vs When to Test

Do not try to formally prove everything. Use each tool where it shines:

- **Prove with Z3:** money and ledger math, array index bounds, pagination limits, fee calculations, and counter invariants.
- **Test with `test` and `fuzz`:** JSON parsing, string formatting, HTTP routing, file I/O, and multi-step user workflows.

Check the [verified ledger](../../examples/verified_ledger.mg) with
`magic check --no-cache examples/verified_ledger.mg`. It proves that a debit
and credit have equal magnitude, both balances stay non-negative and their
sum stays constant under the stated input bounds.

Next: [Chapter 9: Fuzzing & Crash Simulation](ch09-fuzzing-and-crash-simulation.md).
