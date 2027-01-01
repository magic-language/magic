# Magic v0.4.1 Z3 contract verification

The release goal is to prove useful ledger, queue and collection contracts without excluding valid executions. Each reachable expression must satisfy its runtime safety checks before its value can justify a later obligation. Each normal return, including propagation by `?`, must satisfy the declared postconditions. Treat unknown, timeout, unsupported operations, malformed solver replies and missing dependencies as unverified. This is a test specification. No compiler change is included.

## Measured baseline

I copied the clean Magic v0.3.0 checkout at `74532160c5e880afc1d79799f265ea6d7b5947ac` into a disposable directory and added only the two integration targets to its tests. Both compiled with warnings denied. The uncached run used Z3 4.13.3 and exited with status 101, with zero ignored tests.

| Integration target | Tests | Passed | Failed |
| --- | ---: | ---: | ---: |
| [Correctness](tests/v041_prover_correctness.rs) | 31 | 23 | 8 |
| [Coverage](tests/v041_prover_coverage.rs) | 43 | 24 | 19 |
| Total | 74 | 47 | 27 |

Each fixture passes through the Magic lexer, parser, expression ID assignment, checker, specialization and `prove_program(..., false)`. The harness requires a unique target, accepts a generated handler specialization for its source function, and checks other reported functions too. Positive cases require an actual obligation. Negative cases require the specified obligation to produce `z3: sat`. The three alias cases also accept a specific conservative alias refusal. A frontend error or solver failure cannot satisfy a negative case.

The eight correctness failures comprise four accepted goals, one missing proof, two unsupported operations and one Z3 protocol error. Four coverage failures currently stop at the checker's `invalid_old` diagnostic. Those tests deliberately specify a language extension. All other fixtures reached the prover.

## Where verification goes wrong

Line numbers refer to the baseline source. The first three rows account for all four unexpected successes.

| Evidence | Responsible code | Required behavior |
| --- | --- | --- |
| Both `price(256)` and `units_of(Lot(units: 256))` verified a return value of zero. Running the same functions in the VM printed `256 256`. | `src/prove.rs:2922–2938` returns the original integer term and emits a target range check for a cast. Lines 4200–4230 assume captured checks from input invariants and preconditions. | Magic narrowing keeps low bits. Model conversion at target width with the correct signed interpretation. The low byte of 256 is zero. The input must remain feasible for both contracts. |
| `lookup` proves `old(xs[k]) == 3` for `Some(k)` holding 1, with outer `k = 0` and entry elements 3 and 4. The true dual expecting 4 fails. | `ExprKind::Old` at 2618 uses the supplied entry environment. Quantifiers extend it at 2636. Expression matches at 3027–3045 extend only the live arm environment through `match_pattern`. | Keep lexical pattern and quantifier binders in scope while reading entry storage. Use the payload as the index. Check arm reachability, shadowing and bounds. |
| `grow` proves `ensures false` when a boolean list has the maximum modeled signed length and is pushed. | The push branch at 2837–2856 adds `len < i64::MAX` directly to the path condition. | Emit a guarded length obligation before assuming successful growth. This is a symbolic boundary test. It allocates no maximum-sized list. |
| `corrupt` yields an empty proof list for a local account mutated to a negative balance. | Function selection at 4155–4166 consults explicit clauses, loop invariants and selected signature types. A local invariant-bearing value alone never triggers verification. | Select functions constructing or updating invariant-bearing locals. Check affected enclosing values at mutation, including a bad write repaired before return. |
| A safe debit via `lower(mut a.balance)` fails even with a positive starting balance. | `eval_call_callee` writes a fresh value at 2285 through `write_resolved_lval` at 2046–2070. Enclosing invariants are checked before the callee postconditions at 2304–2312 constrain that value. | Build the simultaneous post-state and apply verified callee facts before checking the caller's enclosing invariants. Keep the zero-balance overdraw case failing and propagate failed dependencies. |

## Three implementation slices

The slices own distinct behavior. Each count below is the number of failing baseline tests assigned to that slice.

### 1. Integer conversion and list operations (7)

- Own integer casts, list range evaluation and push obligations. Use width-specific signed and unsigned terms for casts in bodies, preconditions, postconditions and invariants. Keep checked arithmetic separate from explicit wrapping operations. Preserve truncation toward zero, dividend-signed remainder, zero checks, signed minimum divided or reduced by minus one, and shift counts in `[0, width)`. Keep the existing `eval_binary` checks at 2392–2490. The arithmetic and shift regressions already pass.
- `ExprKind::Slice` at 3021 currently rejects ranges. Dispatch by type. For a list, evaluate the source and bounds once in source order. Prove `0 <= lo <= hi <= len`, default omitted bounds to zero and length, and model the half-open result with length `hi - lo` and element `xs[lo + k]`. Preserve the runtime's copy semantics and any sharing inside copied elements. Let slice 3 supply text semantics.
- Prove growth before adding one. Preserve the old prefix, store the new tail and update the length. Reconcile the two unrestricted push fixtures in `push_preserves_i64_len_bound` at 5405 with the new policy by giving successful cases explicit headroom. Keep a separate failing maximum-length test. The prior tests assume successful allocation at every modeled length.

### 2. Snapshots, mutation and induction (8)

- Own proof selection, post-state construction, lexical scope, alias checks and loop induction. Preserve function-entry values for `old` and fresh call-entry values for each nested call. Keep logical binders visible in entry expressions. Do not expose `result` or arbitrary later locals as entry values.
- `src/check.rs:3868,4271,10853–10861` restricts `old` to postconditions. Permit it in loop invariants with explicit entry scope. The `while` and range `for` branches in `src/prove.rs:3309–3548` pass no snapshot at initialization, step assumptions, preservation or exit. Thread one function-entry snapshot through all four phases. A write before the loop distinguishes function entry from loop entry.
- Retain alias tracking at 609–690 and 1850–1879. External lists of the same element type can share storage across parameters or fields. Either model all affected reads and writes consistently or refuse that mutation. Prove independence for separately constructed lists. Preserve the evaluation order of mutable argument targets.
- Retain the write analysis at 1123–1500 and selective replacement of modified values at 1544–1614. Include condition effects, helper calls, indexed writes and pushes. Keep untouched variables, sibling fields and index-only lengths. Preserve pre-loop state on empty ranges. Check entry, every reachable step, early returns and exit separately.
- Prove the queue price from an unchanged rate, the ledger balance plus paid total, and bounded prefix properties over `0..i`. These include sorted nonnegative indices and per-row conservation under swaps with an unchanged suffix. Reject the broken prefix during induction and the wrong snapshot at initialization. Guard quantified safety checks by range and short-circuit evaluation.
- Keep current tag conventions, first matching arm and payload semantics at 2859–2889 and 3027–3176. Exercise all four predicates with `match` and `?`. A propagated error returns the current mutation state and original payload. Success alone reaches subsequent statements. Slice 3 supplies string payload values.

### 3. Text values, SMT names and counterexamples (12)

- Own text encoding, text ranges and solver-facing names and models. Strings become opaque or unsupported at 2531–2548. Addition at 2406–2409 loses their content. The length branches at 2859 and 2915 only handle lists. Represent immutable text with byte-accurate length and equality, including through branches, loops and enum payloads. Distinguish different strings of equal length. Bound concatenation and preserve the full-range identity.
- Use UTF-8 byte offsets. Clamp text slice endpoints, return empty text for reversed endpoints and account for replacement characters at split boundaries. VM checks returned lengths 7 for the escaped literal, 3 for the first byte of a two-byte character after replacement, 5 for the clamped full word and 0 for the reversed range. Do not equate Unicode scalar count with byte length. Encode quotes, backslashes, newlines and NUL as data. A byte sequence representation or constant folding can avoid raw SMT string interpolation.
- `smt_legal_sym` at 859 escapes unusual bytes but leaves the valid Magic name `as` unchanged. Z3 rejects its declaration in both handler fixtures. Use fresh solver identifiers from a private namespace and a separate source-name map. Keep the hidden NUL-prefixed provider from `src/check/systems.rs:224–230` distinct from the visible `provider_1.cents`. The existing hidden-provider test already passes. Keep strict framed solver status and model parsing.
- `declare_sym` at 946, the global watch list at 4427 and `parse_model_strict` at 4024–4075 expose internal suffixes and omit computed locals. Record observable values at each obligation. Recover `xs.len() = 2`, `rate = 4` with `total = 12`, and the failing iteration `i = 2` with `total = 2`. The last model currently also includes an unrelated exit value. Retain dotted field names, negative signs and Boolean values. Suppress generated names, inactive payloads and hidden providers. Keep diagnostics tied to the failed obligation and line.

## Reproduction and release criteria

Run from a disposable Magic copy with both files installed in its tests directory and Z3 available.

```sh
RUSTFLAGS="-D warnings" cargo test --release --offline --locked --no-run --test v041_prover_correctness --test v041_prover_coverage
RUSTFLAGS="-D warnings" cargo test --release --offline --locked --no-fail-fast --test v041_prover_correctness --test v041_prover_coverage -- --test-threads=4
```

For v0.4.1 require all 74 tests to pass without filtering, plus the existing prover unit tests and checker integration suite. Check both truth values for each new encoding, retain dependency invalidation, and invalidate stale proof caches when semantics change. The baseline measures these fixtures only. It does not establish general soundness.

