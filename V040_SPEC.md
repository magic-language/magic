# Magic v0.4.0 | Safe portable kernels and scoped storage

Design and executable acceptance criteria for v0.3.0 at `7453216`. This package changes no compiler source. The target is checked Magic with predictable memory use, equivalent results on four engines, and measurable native execution against optimized C and Rust.

## Baseline and safety boundary

- Preserve v0.3.0 source compatibility. Keep checked scalar arithmetic, immutable views, ordinary growing lists, lexical cleanup, ownership, diagnostics, capability checks, sandbox budgets and runtime entry preconditions.
- All new Rust paths, references and harnesses use safe Rust. No new unsafe blocks, unsafe impls, FFI escape hatches, target intrinsics requiring unsafe, unchecked indexing or unchecked memory APIs. No Magic raw pointers, casts to handles or user switch for disabling checks. Existing compiler internals such as the Wasm host bridge and VM volatile wipe predate this work. Do not count those as new safe code or rely on them to implement these features.
- Keep the existing parser forms for type names, generic applications, method calls, `mut` call arguments and lexical blocks. Add no independent vector expression grammar, arena declaration syntax or proof annotation. Resolve static constructors in the checker before looking up the receiver as a variable.
- Run region analysis on unoptimized MIR before native selection, optimization and execution. Target support has two gates in `src/mir/codegen.rs`, dependency collection and eligibility. Cover both. Ordinary programs without contracts do not gain solver dependencies.

## Portable SIMD

### Source contract

| Value | Lane | Lanes | Storage | Comparison result |
|---|---|---:|---:|---|
| `u8x16` | `u8` | 16 | 16 bytes | mask of 16 |
| `i64x4` | `i64` | 4 | 32 bytes | mask of 4 |
| `f32x4` | `f32` | 4 | 16 bytes | mask of 4 |
| `f64x2` | `f64` | 2 | 16 bytes | mask of 2 |

```magic
fn scan(xs: [u8]) -> i64 {
    let v: u8x16 = u8x16.load(xs, 1)
    let hit = v.eq(u8x16.splat(123))
    if hit.any() { return hit.movemask() }
    return 0
}
fn shift(mut xs: [i64]) {
    let a = i64x4.load(xs.view(1, 6), 0)
    let b = a + i64x4.splat(2)
    b.store(mut xs.view(1, 6), 1)
}
```

For vector V, lane T and width W, typecheck these exact operations.

| Form | Result and rules |
|---|---|
| `V.splat(x)` | V with T copied to all lanes. Contextualize literals as T. |
| `V.load(src, offset)` | V copied from W consecutive T elements. The source is `[T]`, an immediate `xs.view(lo, hi)`, or for bytes a `BytesView`. |
| `v.store(mut dst, offset)` | Void. Destination is a writable `[T]` place or its immediate `.view(lo, hi)` window. A named `BytesView` is read-only. |
| `v.extract(i)` | T, lane numbered from zero in ascending memory order. |
| `a + b`, `a - b`, `a * b` | V, same shape and type, lane-wise checked integer or IEEE floating operation. |
| `a.min(b)`, `a.max(b)` | V, lane-wise scalar Magic min or max. |
| `a.eq(b)`, `a.lt(b)` | Opaque inferred mask of W lanes. Equality and strict less-than follow T, including unsigned byte order. |
| `m.movemask()`, `m.any()`, `m.all()` | Nonnegative i64 with bit i equal to lane i and high bits clear, bool for at least one true, bool for all true. |

Vectors are copyable independent values valid in locals, argument positions and returns. Masks are distinct from vectors, integers and booleans. No implicit numeric conversions, scalar broadcasts or shape changes. Report `simd_type` for invalid receivers, lane types, shapes, mask misuse, missing mutable destination marker, invalid offset type and stores to immutable byte views. Use the existing `readonly_mutation` for readonly parameter writes. Existing borrowed-view and alias rules apply. Immediate windows add just these two consumers to the loop-only rule. No stored mutable views. Byte subviews use relative offsets. A vector extracted from a view carries no borrowing edge.

Evaluate receiver and operands once in source order. Use i64 offsets, bounds and indices. Check `0 <= lo <= hi <= len`, then `offset >= 0 and W <= window_len and offset <= window_len - W` before address calculation or access. Check extract with `0 <= i < W`. No overread, alignment precondition, wrapping offset or partial store. A failed check traps with `out of bounds`. Any overflowing integer lane traps with `integer overflow`, including a lane that is never extracted. For floats round each operation at lane precision, disable contraction and reassociation, preserve signed zero, return the numeric argument when exactly one min/max input is NaN and use negative zero for min and positive zero for max of opposite zeros. Ordered eq and lt are false for NaN. Preserve copied bits on load, store and extract. Use a quiet canonical NaN for arithmetic producing NaN, including two NaNs in min/max.

### Representation and execution

- Use `Type::Simd(SimdKind)` with `U8x16`, `I64x4`, `F32x4`, `F64x2` and `Type::Mask(u8)` with lane count. Display source names, carry lane sizes through layout, monomorphization and target selection, and make vectors and masks drop-free. Do not route vectors through scalar integer promotions. Lower to typed `MirExprKind::Intrinsic` names `simd_splat`, `simd_load`, `simd_store`, `simd_extract`, `simd_add`, `simd_sub`, `simd_mul`, `simd_min`, `simd_max`, `simd_eq`, `simd_lt`, `simd_movemask`, `simd_any` and `simd_all`. Ordinary arguments are receiver first then source operands, excluding static type receivers. Load uses base and offset, store uses vector, base and offset. Window variants append `_window` to the name and insert lo and hi immediately after base. Keep owner and view alive through access. Stage scalar operands before a potentially invalidating expression or reject an overlapping mutable borrow. Mark stores as writes and trapping operations as observable. Never let unused lanes, inlining or folding hide a trap.
- VM uses fixed-size safe Rust lane arrays or an inline bit representation, scalar checked operations and checked slice access. No per-operation Vec, Arc, boxed lane or temporary list. Preserve instruction and storage accounting. Use existing scalar execution as the parity oracle.
- Native dev and release emit live Clang typedefs using `__attribute__((ext_vector_type(W)))` over `uint8_t`, `int64_t`, `float`, `double`. Use local vector temporaries and fixed-size memcpy for unaligned memory. Check overflow before signed operations or compute via defined unsigned operations with checked overflow masks. Keep real vector comparisons, arithmetic and reductions, without scalar loops disguised by unused typedefs. Use the same ABI in single and split translation units. Neither heap nor arena allocation belongs in these kernels.
- Wasm supports all four shapes without requiring a SIMD extension. Lower to fixed locals, lane operations or equivalent v128 chunks, including two chunks for i64x4. Preserve f32 rounding and lane order. Check against the logical slice length before memory access, and lower relative byte views to checked offset and length. Permit the byte-view operations used by the tests on Wasm even though v0.3.0 marks views native-only. Trap with Wasm unreachable, never a memory fault as a substitute. No extra host imports.
- Z3 may conservatively refuse a contracted SIMD operation with an unsupported-proof diagnostic. Vector checks are never licensed by a scalar proof.

## Lexical arenas

```magic
struct Node { value: i64, next: i64 }
fn answer() -> i64 {
    arena {
        let first: ArenaRef<Node> = arena.alloc(Node(value: 11, next: 1))
        let nodes: [ArenaRef<Node>] = arena.list(2)
        nodes.push(first)
        nodes.push(arena.alloc(Node(value: 31, next: -1)))
        return first.value + nodes[first.next].value
    }
}
```

- Preserve the two-argument initialized forms `arena.slice(n, init)` and `arena.alloc(n, init)`, including their old growth and cleanup rules. Preserve `arena_bytes`. The overload discriminator is arity. `arena.alloc(value)` takes one concrete drop-free struct S, evaluates it once and yields immutable `ArenaRef<S>` in the innermost live arena. Access fields directly as `ref.field`. Copying a handle aliases one allocation. No direct constructor, null handle, integer conversion, user free or implicit heap promotion. Read-only helper parameters are allowed. Scalar field reads are independent snapshots.
- `let xs: [T] = arena.list(cap)` requires a contextual list type and i64 capacity. Length starts at zero. Reserve a fixed backing store and a shared header in the current arena. Only initialized elements are visible. Aliases share length, capacity and storage through calls. Support len, index, mutable index assignment, push, extend and pop with normal list semantics. Pop releases a slot. An empty pop yields None. Self-extend snapshots the original length and handles overlap. Zero capacity is valid. Negative capacity and growth past the bound trap with `arena list capacity` before mutation. Arithmetic overflow in size or insufficient arena space traps with `arena out of memory`. Bounds use length, including before the first push. No spill to the heap.
- Payloads may contain fixed-width numbers, bool, vectors, masks, other recursively drop-free plain structs and handles from the same or a longer-lived region. Exclude linear, managed, allocating, mutable shared, borrowed-view or drop-requiring fields and list elements. Reject unsupported payloads and non-struct single allocations with `arena_payload`, missing scope with `arena_required`, missing element context with `type_inference`. Avoid extending the exemption to strings merely because `Type::is_scalar` includes them.
- Keep `StmtKind::Arena`, `MirStmt::ArenaScope`, `SliceAlloc` for old initialized forms and existing unwind counts. Add `Type::ArenaRef(Box<Type>)`, `arena_object(value)` and `arena_list(cap)` MIR intrinsics, with result type carrying S or T. Use existing FieldGet, SliceGet, SliceSet and list operations with handle-aware field access and a bounded header flag. Even absent a syntactic push, include bounded element types in shared-header layout selection. Do not optimize the allocation away into a heap clone or pure value. Treat allocations as fallible and observable.
- In `check.rs`, propagate the origin region with the value, including through wrappers, aliases, match, branch joins and nested fields. In `mir_regions.rs`, feed both new constructors to `Arena(self.depth)` plus any input provenance. Extend `Flow::expr_inner`, contents edges, place stores, callback captures, interprocedural summaries and their fixed point. Treat handles as region-bearing even if the machine representation is one word. A scalar projection or full SIMD load clears result provenance after checking the source. A copied list of handles still carries its contents' provenance.
- Reject return of local region data, Result error propagation by `?`, assignment into older locals, fields, lists or other reachable storage, including indirect writes through helpers. Reject channel send, mutex construction or lock publication, spawned arguments and captures in parallel callbacks even if the task would join inside the arena. A shorter lifetime cannot flow into a longer one. Allow ordering in the other direction. Diagnose with `arena_escape`, a positive source line, function, message identifying arena data and an actionable hint. Analysis runs before DCE and independently of the selected engine.
- Native uses the existing aligned, checked 4 MiB bump allocator, arena mark and cleanup path. Store drop-free object data and bounded headers/payloads in that storage. Use checked multiplication and alignment. Distinguish bounded headers from a growable initialized slice. Never chain a bounded header or object onto `mg_growth`, retain/release individual nodes, or free its backing storage. A scope containing only these allocations restores its mark in O(1). Mixed scopes keep v0.3.0 cleanup of legacy growth and managed elements. Restore the exact prior mark on normal fallthrough, return, break, continue and `?`. Preserve nested and task-local arena separation.
- VM uses safe typed backing slots or checked offsets with scope marks and budget charges before reserve. Preserve logical element widths and cap metadata on aliases. Rewind drop-free storage in bulk. Wasm uses bounded linear memory, checked alignment, saved arena offsets and existing unwind marks, with capacity distinct from current length. Keep ordinary list layout behavior available in all engines. No per-object native heap, VM heap fallback on budget exhaustion or Wasm heap spill. Contracts referring to arena allocation or mutation require a sound model or explicit unsupported-proof failure.

## Z3 evidence for native release

Use the existing `requires`, `ensures` and loop `invariant` syntax inside the relevant braces. The neighboring-element stencil counts rises. The prefix kernel writes the running count of positive elements. Both already prove in v0.3.0 with Z3 and contain residual checks in release C.

```magic
fn stencil(xs: [i64], start: i64, n: i64) -> i64 {
    requires start >= 0 and start <= n and n < xs.len() and n <= 1000000
    let mut i = start
    let mut sum = 0
    while i < n {
        invariant start <= i and i <= n
        invariant 0 <= sum and sum <= i
        if xs[i + 1] > xs[i] { sum += 1 }
        i += 1
    }
    return sum
}
```

1. The checker keeps normal contracts and the runtime `MirStmt::Assert` precondition at entry. Verify the concrete function after monomorphization. Generate guarded obligations for i64 width, each evaluated index, each individual addition and each indexed store, including compound assignments. For the loop above, entry and induction establish `0 <= sum <= i < n <= 1000000` on the taken body. Consequently both offsets are in range and the incremented count and induction variable fit i64. For prefix require `0 <= n <= xs.len()`, the same finite bound and both invariants. The old element is read before it is replaced.
2. In `prove.rs`, preserve the identity of each obligation through `read_index`, resolved lvalue writes and overflow checks. Discharge the negation of the implication from the current path facts to the exact safety predicate. Accept only unsat. Include entry checks, induction base and step, all relevant paths and operand evaluation order. For bounds the predicate is `0 <= i and i < current_length`. For addition use mathematical addition and the concrete integer type's inclusive limits. No reasoning from wrapping integer operations. The precondition itself and its potentially trapping expressions cannot assume their own truth.
3. A successful function name or source line is insufficient evidence. Supply a site table keyed by concrete function, stable AST expression or statement path, operation kind, occurrence, width and signedness. Different operations on one line are distinct. Preserve the matching base, index, length and SSA or binding versions in the proof context. A write, resize, reassignment, opaque call or alias mutation invalidates dependent facts unless proved harmless. Unknown identities default to Runtime. Only transfer evidence for a site whose complete set of obligations passed. Unreachable or unsupported sites without obligations receive no new authorization.
4. Keep original unoptimized MIR for region checking, VM, native dev and Wasm. A simple integration is to lower again for native release with an optional site table after proof success. Make the second lowering deterministic and consult evidence where BinOp, SliceGet, SliceSet and MirPlace::Index receive their `Check` fields. Use `Check::Proven` only for that operation. Preserve provenance through equivalent inlining and remapping and drop it when operands or guards change. Do not enable the pass from generic `for_build(true)`, which Wasm also calls. Preserve the independent v0.3.0 `mir_opt/ranges.rs` local analyses and their existing dev/release behavior.
5. In native release use direct element addressing and plain overflow-free arithmetic at proven sites, preserving evaluation order, mutation, retain/release and alias semantics. No hidden helper, repeated branch, inline panic or overflow builtin in the proved hot loops. Preserve the runtime entry guard for ordinary callers and exports. Keep runtime checks at every unproved site, including uncontracted callers of proved helpers. An invalid runtime argument to a proved function traps before the first access. Invalid static invariants or disproved mandatory obligations still fail check and build. A solver failure must never yield a new permission. Without Z3 ordinary code still compiles with checks.
6. Keep `prove_program` and CLI JSON compatible. A legacy cache hit only stores a hash and obligation count. Re-establish site evidence before using it, or keep the checks. Never recreate a site table from a count or `proved_funcs`. Continue to honor `--no-cache` and `MAGIC_NO_CACHE`.

## Three disjoint implementation slices

Assign one owner per row. Workers can develop in parallel using the interfaces below. The coordinating thread combines the three file sets and runs the existing and new suites. No worker edits the acceptance tests, manifests, common test helper or another owner's files.

| Owner | Exclusive paths | Accountable outcome |
|---|---|---|
| A, language and MIR | `src/ast.rs`, `src/lexer.rs`, `src/parser.rs`, `src/fmt.rs`, `src/mono.rs`, `src/modules.rs`, `src/check.rs`, `src/check/**`, `src/mir.rs`, `src/mir/**`, `src/mir_regions.rs` | All new type forms, method dispatch, mutability, ownership, lexical flow, typed intrinsics, eligibility on both targets and the optional evidence hook during lowering. Verify checker positives and negatives plus existing view and ownership tests. |
| B, portable execution | `src/vm.rs`, `src/vm/**`, `src/wasm.rs`, `src/wasm/**`, `src/wasm_api.rs`, `src/sim.rs`, `src/sched.rs` | Safe VM and Wasm representations, arithmetic, masks, memory windows, budget enforcement, bounded lists and scope unwind. Verify exact outputs and traps against scalar results, including real Node execution. |
| C, native and proving | `src/prove.rs`, `src/prove/**`, `src/main.rs`, `src/mir_opt.rs`, `src/mir_opt/**`, `src/release_c.rs`, `src/release_c/**` | Z3 site evidence, native-only activation, optimization preservation, native SIMD and bounded storage, single and split C units, C audits, sanitizers and performance. Verify the two proved loops and every negative control. |

A publishes the shared type and intrinsic names above and an additive `mir::lower_program_with_facts` alongside the existing `lower_program`. Define `mir::ProofSite` and `mir::ProofFacts` in A's files. Use a HashSet of exact sites, constructed by C. A owns a deterministic shared site constructor for AST expressions and synthetic statement operations, including `+=` and indexed assignments. C provides a sibling proof entry that returns ordinary proof results and those facts, calls the optional lowering only after successful native release verification and owns every native emitter change. Use no dependency from portable MIR on the host-only prover. B consumes A's typed operations directly. New submodules stay beneath the owner's listed paths. Keep all existing public entry points usable with empty facts. Integrate A's shared definitions first and resolve any follow-up in the owning slice.

## Executable acceptance

Copy the three Rust files into the existing Magic `tests` directory next to `common/mod.rs`. The tests use the v0.3.0 `Project`, `check`, `proof`, `run` and engine helpers. The Linux verification environment provides Rust, Cargo, POSIX sh, Clang with sanitizers, Z3 and Node. Missing Node fails parity. No test is ignored and correctness does not depend on a benchmark flag.

```sh
RUSTFLAGS="-D warnings" cargo test --release --offline --locked --no-run --test v040_portable_simd --test v040_scoped_arenas --test v040_z3_elision
RUSTFLAGS="-D warnings" cargo test --release --offline --locked --no-fail-fast --test v040_portable_simd --test v040_scoped_arenas --test v040_z3_elision
MAGIC_BENCH_STRICT=1 RUSTFLAGS="-D warnings" cargo test --release --offline --locked --no-fail-fast --test v040_portable_simd --test v040_scoped_arenas --test v040_z3_elision -- --test-threads=1 --nocapture
```

- A project-local Clang forwarding script copies the exact single translation unit before the compiler deletes it. The tests force uncached compilation. Function extraction ignores prototypes, helper definitions and unrelated runtime text. The audit expects existing `mg_fn_*` kernels and ordinary slice ABI. It checks the requested `mg_idx_chk` and `mg_add_i64_chk` spellings plus v0.3.0's actual `mg_checked_index`, `mg_slice_get_*`, `mg_slice_store_*`, `mg_slice_elem_ptr_*` and `mg_add_chk`. Unproved code must contain bounds and addition calls and fail on adversarial inputs. Proved code must still contain useful indexing and arithmetic. The two release audits cover neighboring reads, an inlined copy when present, prefix reads and writes, branch-local additions and induction.
- The SIMD audit checks all four Clang vector declarations and actual vector operations in LLVM IR with both loop and SLP auto-vectorization disabled. It checks emitted kernel bodies for allocators, instruments direct C allocator requests throughout the translation unit and verifies unchanged arena position with preallocated inputs. These measurements cover native kernels, excluding driver setup, compiler, process startup and unrelated runtime allocations.
- The arena audit uses 100 independently reset complete binary trees of 32,767 nodes, with child indices, distinct bump-allocated structs and a bounded list of references. A probe on the existing `mg_arena_restore` requires 100 restores, an unchanged growth chain, a consistent nonzero peak within 4 MiB, no per-node traversal and a final zero mark. No heap allocator requests may occur. A separate stock release executable must contain ASan instrumentation, produce the expected checksum, have clean stderr and exit successfully with leak detection enabled. Structural checks catch traversal on the tested path. Wall time alone cannot establish asymptotic complexity.
- C and Rust references compile at `clang -O3` and `rustc -O` on every benchmark invocation. Magic kernels are the captured native release functions called directly with explicitly prepared buffers. No compiler time, file read, buffer setup or stdout formatting enters kernel timing. Every run checks a separate deterministic oracle. A 64 MiB byte buffer is scanned for byte 123 with a sum of lane masks. The dot product uses two 32 MiB f32 arrays, four accumulators and exactly representable products. The tree comparison includes allocation, linkage, traversal and reset. The stencil visits one million elements with 32 different starting offsets.

| Workload | Expected result |
|---|---:|
| Byte masks | 1095096192 |
| Dot product | 4194304 |
| Trees | 53844372750 |
| Stencil | 26391320 |

With `MAGIC_BENCH_STRICT=1` only, take seven rotating-order samples after a correctness warm-up, report monotonic wall-clock medians and require Magic to take at most twice each reference median per workload. This 2x threshold is a proposed acceptance budget. Run on an idle host with one test thread. Default runs execute the same work and validate results with timers disabled.

### Red baseline at 7453216

| Suite | Tests | Passed | Expected failures |
|---|---:|---:|---:|
| Portable SIMD | 9 | 0 | 9 |
| Scoped arenas | 12 | 1 | 11 |
| Z3 elision | 9 | 7 | 2 |
| Total | 30 | 8 | 22 |

The baseline lacks vector types, one-argument object allocation, ArenaRef and bounded arena lists. Both Z3 examples prove and execute correctly but retain checked C calls. Legacy initialized arena allocation, dev checks, negative proof and trap controls, and the stencil comparison pass. All four C and Rust reference pairs were also compiled and run independently. New SIMD and tree kernel performance and sanitizer success remain acceptance criteria until the compiler supports them.

