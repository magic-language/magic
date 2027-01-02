# Magic language specification

This is a working specification for Magic. It describes what a programmer can rely on today and identifies limits of the current implementations. Syntax, binary layout and the host interface can still change.

## Why Magic

A reviewer should be able to answer three questions quickly. What does this function compute? Which outside resources can it use? What must be true before and after it runs?

Magic puts those answers in ordinary source. A function declares its inputs and result. A `needs` clause lists effects. A contract records a property that the checker can verify for every supported input. Most functions need only a signature and a body.

The same constraints make independent edits easier to merge. Braces survive reindentation. A formatter keeps edits consistent. A check reads source and imports afresh. Tests live beside the functions they explain. `magic inspect` displays signatures, capabilities and proof results together. For a quick start, run `magic skill` or read [the routing plugin](examples/sandboxed_plugin.mg).

## Files and control flow

A UTF-8 `.mg` file contains declarations. A program run with `magic run` starts at a zero-argument `main()`. A test file can omit `main`. Use `import lib/pricing` to load `lib/pricing.mg` relative to the current file. Imports are deduplicated. A `module name { ... }` groups declarations and defines who can construct and consume its linear resources.

The compiler resolves `std/*` imports from its embedded standard library. The
modules `std/url`, `std/router`, `std/ws`, `std/uuid` and `std/datetime` use
their final path segment as the default namespace. For example, `import std/ws`
exposes `ws.accept_key`. Use `as` to choose another namespace. Their functions
work on caller-supplied data without capabilities. The
[standard library reference](docs/stdlib.md#web-and-timestamp-modules) describes
the URL, routing, WebSocket, UUIDv7 and RFC 3339 APIs.

Use braces for blocks and newlines between statements. Indentation is cosmetic. Omit semicolons. Write `} else if condition {` or `} else {` between branches. `magic fmt` writes the canonical four-space layout. Parsing and formatting both require braces.

```magic
fn total(xs: [i32]) -> i64 {
    let mut sum: i64 = 0
    for i in range(xs.len()) {
        sum = sum + i64(xs[i])
    }
    return sum
}

test "widen before adding" {
    assert total([2147483647, 1]) == 2147483648
}
```

- `if` and `while` take a `bool`. `for x in xs` visits elements in order. `range(n)` starts at zero. `range(a, b)` starts at `a` and excludes `b`. Increasing ranges with the end at or below the start are empty. Use `continue` for the next iteration and `break` to exit.
- Postfix calls, fields, indexing and `?` bind most tightly. Next come unary `-` and `not`, then `* / %`, then `+ -`, comparisons, `and`, `or` and finally implication `=>`. Boolean operators short-circuit. Use parentheses to make the intended grouping clear.
- `return` exits the function. Without a result type the function returns `void`. Expressions of type `void` still run their effects and checks.
- `assert condition` traps if the condition is false. A trap stops the run. To let callers recover, return a value describing the failure.

## Values and arithmetic

A local's type comes from its initializer or an annotation. Integer literals take the expected integer type and default to `i64`. Floating literals default to `f64`. The compiler rejects out-of-range literals, including `let n: u8 = 300`. To mix two numeric widths, convert explicitly before the operation.

| Type | Rules |
| --- | --- |
| `i8 i16 i32 i64` and `u8 u16 u32 u64` | Signed and unsigned integers. Arithmetic checks the declared width. |
| `f32 f64` | Floating-point operations round individually. |
| `bool` | `true` or `false`. An integer condition is a type error. |
| `str` | Immutable UTF-8 text. Lengths and offsets count bytes. |
| `[T]` | A typed, indexed sequence. `List<T>` is another spelling. |
| `Map<K, V>` | A mutable mapping. Keys have a deterministic order for display and enumeration. |
| `Option<T>` and `Result<T, E>` | Tagged values for absence and failure. |
| `void` | A single value for operations with no useful result. |

Integer overflow, division by zero and remainder by zero trap. Signed division truncates toward zero. The remainder takes the sign of the dividend. Negating the signed minimum, taking its absolute value, or dividing it or taking its remainder by `-1` traps. List sums check every running total in input order.

An explicit integer conversion such as `u8(x)` keeps the low bits when narrowing. It can lose information. A float-to-integer conversion truncates toward zero, clamps to the destination range and maps NaN to zero. With one NaN, `min` and `max` choose the other argument. On opposite signed zeros `min` picks negative zero and `max` picks positive zero.

## Records, choices and calls

Use `struct Order { ... }` for fields and `Order(item: "tea", qty: 2)` to construct a value. A generic function like `fn first<T>(xs: [T]) -> T { return xs[0] }` specializes at compile time. `impl Order` groups methods with receivers `self`, `mut self` or `move self`. The [traits chapter](docs/book/ch07-traits-and-generics.md) shows how to share generic behavior.

A local declared with `let` can be reassigned in the current language. Use `let mut` to signal intent. Parameters are different. A `mut` parameter can update a caller's variable or field. Arguments evaluate from left to right. A value argument captures its fields when evaluated. A `mut` argument refers to the caller's storage at function entry. Struct assignment evaluates the new value before replacing the old one.

An `enum` can carry different fields per variant. A `match` evaluates the input once, uses the first matching arm and binds the active fields. A wildcard `_` matches any remaining value. Integer patterns must fit the matched type.

```magic
enum Ticket {
    Adult(i64)
    Child
}

fn price(ticket: Ticket) -> i64 {
    match ticket {
        Adult(cents) {
            return cents
        }
        Child {
            return 0
        }
    }
}

test "a child enters free" {
    assert price(Ticket.Child) == 0
    assert price(Ticket.Adult(500)) == 500
}
```

Use `Some(x)` and `None` for an optional value. Use `Ok(x)` and `Err(e)` when a failure needs an explanation. Inside a function returning the matching kind, postfix `?` extracts success or returns the failure immediately. Active arena and task scopes unwind on early return. The [log analyzer](examples/log_analyzer_cli.mg) propagates a standard-input error with `?`.

## Text and collections

```magic
fn first_word(line: str) -> str {
    return line.trim().split(" ")[0]
}

test "the first field is a UTF-8 view" {
    assert first_word("  café 20") == "café"
    assert "café".len() == 5
    assert "-1".parse_i64() == Some(-1)
    assert "bad".parse_i64() == None
}
```

- `text.lines()` understands LF and CRLF. A final newline adds no extra line. `line.split(",")` preserves empty fields. An empty separator also creates boundaries before and after each Unicode scalar. Loops over lines and parts and the first-field form scan views directly. Saving split fields in a variable builds a list of views.
- `s.find(" ")` gives a byte offset or `-1`. `s.byte_at(i)` gives a byte value or `-1` outside the text. `s.slice(start, end)` excludes the end, clamps the limits and yields empty text for reversed bounds. It shares complete characters with the source and replaces incomplete sequences with U+FFFD. Other methods include `trim`, `starts_with`, `ends_with`, `contains`, `find_byte` and `concat`.
- `s.parse_i64()` accepts an optional sign followed by ASCII digits. Extra text, whitespace or overflow gives `None`. Use `s.trim().parse_i64()` for padded input. The legacy `str_to_int(s)` returns `-1` on failure. The older free function `parse_i64(s)` reads a decimal prefix with wrapping arithmetic.
- Use `"qty={order.qty}"` for interpolation. Quoted strings work inside expressions. Double a brace to print it literally. `StrBuf.new(cap)` builds text incrementally. A `to_str()` snapshot survives later appends. Formatting a cycle or reaching 128 nested values traps.
- `xs[i]` and `xs[i] = v` check the current length. Index zero is the first element. `xs.push(v)` grows the same list. Aliases see changes to elements, order and length. Lists compare structurally by length and elements. Maps, pools and string buffers compare by identity. Structs apply these rules field by field.
- `let counts: Map<str, i64> = {}` starts empty. `set(k, v)` inserts or replaces. `add(k, n)` increments with checked arithmetic from zero if absent. `get(k)` returns an option. `contains(k)`, `remove(k)` and `len()` inspect or update the table. `keys()` returns a sorted snapshot. Map display uses that order too.
- Text compares in UTF-8 byte order. `xs.sort()` sorts numbers, booleans or text in place with NaNs last. `rows.sort_by(earlier)` accepts a named function taking two elements and returning `bool` with no capabilities or mutable parameters. Return true when the first must come before the second. Equal elements can change order. Add an explicit tie-breaker for reproducible rankings.

## Memory and ownership

Choose storage by how long the data should live. The runtime has no tracing garbage collector.

1. Use values for small records and ordinary lists or maps for shared collections. Copying a struct preserves its fields, including any references to those collections.
2. Use `arena { ... }` for temporary work. `arena.alloc(value)` allocates a drop-free struct in the active lexical arena and returns a region-scoped `ArenaRef<T>` handle (recursive links use `Option<ArenaRef<T>>`, lowered as a single nullable pointer in native builds). `arena.list(cap)` creates a fixed-capacity list `[T]` backed by the arena, while `arena.slice(n, initial)` and two-argument `arena.alloc(n, initial)` produce initialized `[T]` storage. A scope restores the arena position in O(1) on exit. Return a computed scalar freely. Returning or storing an arena-scoped handle or list in an outer binding, field, collection, channel, mutex, or `?` error is rejected statically with `arena_escape`.
3. Use portable SIMD values (`u8x16`, `u8x32`, `i64x4`, `f32x4`, `f32x8`, `f64x2`, explicit `fma`, and typed masks `Mask<N>`) for data-parallel kernels. Construction (`splat`, `load`), checked unaligned stores, lane arithmetic (checked for integer overflow, IEEE-754 exact for floats with contraction disabled), comparisons, masks (`any`, `all`, `count`, `first`, `select`), and reductions behave identically across VM, native dev, native release (Clang `ext_vector_type`), and WebAssembly. Parameters marked `noalias readonly` or `noalias mut` require disjoint backing storage and lower to C11 `restrict` element pointers when eligible.
4. Use `Pool<T>` when objects come and go. `Pool.new(cap)` fixes the number of slots. `insert(v)` yields `Some(id)` or `None` when full. Removing an item invalidates its `Id<T>` by changing the slot's generation. A stale `get` or `remove` yields `None` and a stale `set` yields `false`. Keep each ID with the pool that issued it. Zero capacity is valid. Negative capacities or counts above the unsigned 32-bit limit trap.
5. Use `linear struct` for an obligation like a payment hold. Every path must transfer, return or consume it exactly once. Write `move hold` at the call, and `move hold: Hold` in the signature. Only the defining module can call `consume(move hold)`. See [the linear listener](examples/linear_resources.mg).

```magic
fn adjusted_total(n: i64) -> i64 {
    arena {
        let mut costs = arena.slice(n, 2)
        if n > 0 {
            costs[0] = 0
        }
        return costs.sum()
    }
}

test "the first item is free" {
    assert adjusted_total(0) == 0
    assert adjusted_total(4) == 6
}
```

Native builds and the VM reserve up to 4 MiB of lexical arena space per task (`arena out of memory` on overflow). In WebAssembly, the arena shares the module's linear memory (64 pages = 4 MiB total by default, including literals, shadow stack, and heap), so large arena allocations may hit Wasm's ceiling earlier unless built with a larger `--mem-pages`. Growing lists can use additional heap storage. Native arena scopes release their grown buffers on exit. General heap allocations can last until process or Wasm instance teardown. Long-running workloads should measure peak memory. A cycle of struct fields held directly by value is invalid. Use `Option<ArenaRef<T>>`, a slice, or a `Pool` ID for recursive links. Native and Wasm require finite inline layouts for tagged values. Directly recursive enum payloads still need the VM.

## Effects and command-line programs

A function with no `needs` clause can compute and mutate permitted data. It cannot call an operation requiring a capability. Each caller must declare the capabilities used by its callees. A declaration states a requirement. A host or isolate separately decides whether to grant it.

```magic
fn copy_text(src: str, dest: str) -> Result<i64, str> needs { fs } {
    let contents = fs_read_text(src)?
    return fs_write_text(dest, contents)
}
```

| Capability | Call | Result on success |
| --- | --- | --- |
| `io` | `args()` | A fresh list of arguments without the program name |
| `io` | `read_stdin()` | All remaining UTF-8 text through EOF |
| `io` | `eprint(message)` | Byte count including the newline on stderr |
| `fs` | `fs_read_text(path)` | The entire file as UTF-8 text |
| `fs` | `fs_write_text(path, text)` | Byte count after creating or truncating the file |
| `fs` | `fs_append_text(path, text)` | Byte count after appending and syncing the file |
| `fs` | `fs_rename(from, to)` | `true` |
| `fs` | `fs_exists(path)` | `false` for a missing path, `true` for an existing path |

These calls return `Result<T, str>`. Invalid UTF-8 is an error. A write can fail after changing the file. Paths containing a zero byte fail. The separate buffered `File` API closes all aliases together. A repeated close is harmless. Reading or writing after close traps. `fs_sync` returns `-1` on a closed file. `fs_read_i64_buf` changes only complete words.

`print(...)` writes one line, separating values with spaces. `exit(code)` takes a `u8`. Both need `io`. Put arguments after `--` in `magic run file.mg -- arg`. Native executables take arguments directly. Test and isolate runs withhold process arguments, stdin and stderr. In those runs `exit` ends only the current program.

## Proofs and tests

[The verified ledger](examples/verified_ledger.mg) separates rejecting a request from the arithmetic of an accepted transfer.

```magic
fn reserve(remaining: u32, requested: u32) -> u32 {
    requires requested <= remaining
    ensures result + requested == remaining
    return remaining - requested
}
```

- A `requires` clause is a precondition. Every execution mode checks it at entry, including calls from ordinary unchecked callers and Wasm exports. A failed precondition traps.
- An `ensures` clause is a proof goal about the return value `result`. A `while` loop can declare an `invariant` that must hold on entry and after each iteration.
- For functions with contracts or invariants, the checker asks Z3 about the supported paths, arithmetic widths, conversions, assertions, calls and return conditions. A counterexample supplies values that violate the goal. An unsupported operation or unavailable solver can also fail a check. Neither is a successful proof.
- An empty proof list means the program passed static checks without any Z3 obligations. A proved helper gives no blanket guarantee about its caller. Floating-point proofs are unsupported because exact real arithmetic would miss rounding. Mutable calls, string comparisons, `break`, `continue` and recursive expansion can also be unsupported in proofs. Use ordinary tests and runtime assertions for these paths.

Use `magic check file.mg --json` for diagnostics, hints and per-function proof results. Successful proofs are cached under `~/.cache/magic/proofs.cache` by package version and proof inputs. Parallel checks append results. Use `--no-cache` to skip both reading and writing that cache.

`magic test file.mg` runs `test "description" { ... }` blocks. `with fake_clock(1000)` evaluates the starting time once, `advance_clock(5)` moves time forward, and `captured_output()` exposes printed lines. Arithmetic failure in a provider fails that test. See the receipt test in the ledger. Tests run concrete cases and can cover behavior outside the proof language.

## Execution targets and limits

Each program passes through parsing, type and capability checks, generic specialization and verification. A single typed middle representation (MIR) feeds bytecode, C11 and Wasm. Release and Wasm also optimize MIR. The implementation can inline calls, split records into fields, fold constants and remove checks proved redundant at a particular use.

| Command | Execution model | Limits to keep in mind |
| --- | --- | --- |
| `magic run` and `magic test` | Local bytecode VM | Includes test providers, scoped tasks and callbacks. |
| `magic isolate` | The VM with an explicit policy | Checks all declared capabilities, including unused declarations. Starts with none granted. |
| `magic build --dev` | Clang C11 at `-O0` | Requires a local compiler and linker. |
| `magic build --release` | Clang C11 at `-O3` with LTO, host arch tuning (`-march=x86-64-v3` on x86-64, `-mcpu=native` on ARM64, or `MAGIC_CC_ARCH`) and floating-point contraction disabled | Requires a local Clang toolchain. |
| `magic build --wasm` | Direct WebAssembly 1.0 emission | Pure code needs no imports. CLI I/O needs a host. No `fs`. |

A bounds check belongs to a particular index and the current length. An arithmetic check belongs to a particular value and width. Proving that a divisor is nonzero can leave a signed overflow check. An unchanged `x` tested by `is_some()` or `is_ok()` may supply its payload to `x?` directly. A reassignment or a call that may change `x` invalidates the fact. In `magic build --release`, site-specific Z3 proof facts from a fresh, fully verified function run can mark individual bounds and arithmetic sites as `Check::Proven` while preserving runtime entry `requires` checks, dev checks, and all unproved sites. A function's proof status alone never authorizes dropping a runtime check, and missing or failing Z3 never authorizes elision.

**VM.** The isolate defaults to 100,000 instruction units and 64 KiB of tracked storage. `--fuel` and `--mem-kb` change these limits. Arena and tracked heap storage share the budget. The compiler, interpreter and process use additional memory. Nested comparisons spend fuel. The VM's `arena_heap_allocs()` counts nonempty arena requests backed by heap storage. Scoped tasks share fuel, tracked memory and captured output. The VM schedules them in queue order at blocking operations and after 256 task instructions. A fully blocked queue is a runtime error. Isolate parallel operations use input order. `--json` reports failures such as `runtime_error`, `assert_failed`, `fuel_exhausted` or `arena_oom`.

**Native.** Prefer a zero-argument `main()`. Unsupported programs report `native_unsupported` and invalid entries report `native_entry`. The compiler also supports `entry` and benchmark functions. A count argument can select a benchmark in programs without ordinary argument handling. `magic run --bench N` compares a `bench_ledger(n: i64) -> i64` result with the native result.

**Wasm.** The default memory limit is 64 pages of 64 KiB. Set `--mem-pages` at build time. Literals, the 8 KiB shadow stack, arena and heap share linear memory. Exported `str` values pack a byte length in the high 32 bits and an offset in the low 32 bits of an `i64`. Values belong to one instance. Treat collection representations as opaque. Entry points check booleans and narrow integers.

With `--fuel N`, emitted functions charge for entry, loops for iterations and certain initializations for each element. Simple nonempty counted loops can charge their distance once. Other loops charge per iteration. Exhaustion leaves zero. `memory` and the optional `magic_set_fuel` and `magic_get_fuel` exports are reserved. VM and Wasm fuel have different units.

Each `print` makes one numbered `magic.v1` host call. Arguments, stdin, stderr and exit have their own call numbers. The host must check all imports, the declared `magic.needs.*` markers and its own grants before linking. Clock and output providers in Wasm test modules are separate from normal host imports. Programs relying on live clocks, networking, general callbacks or task scheduling should check target support before choosing a build.

**Trust boundary.** The local execution tools are intended for reviewed programs. Capabilities make effects visible. Resource accounting limits specific operations. Neither covers the entire compiler, native process or engine. Untrusted source and execution require independent isolation and limits outside Magic.
