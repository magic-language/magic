# Magic for VS Code

Open [sandboxed_plugin.mg](../../examples/sandboxed_plugin.mg) and run `magic test examples/sandboxed_plugin.mg` in the integrated terminal. Use `magic --help` to find a command, add `--help` to a subcommand for its usage, `magic --version` to identify the compiler and `magic skill` for runnable snippets. The [language guide](../../spec.md) explains each example. Native builds need Clang on `PATH`. You can run this example or build Wasm without it.

The compiler rereads your source and imports on each run. The proof cache is keyed by compiler package version and proof inputs. Parallel checks append new proofs. Use `magic check --no-cache file.mg` to verify without reading or updating the cache.

The extension provides syntax highlighting, indentation rules, the Magic Dark theme, the Owl-M icon, and a built-in zero-dependency LSP client that automatically launches `magic lsp` for live diagnostics with self-healing hints, hover signatures and contracts, go-to-definition, and document formatting. Missing test capabilities point to the test's `with` clause. If a linear value belongs to another module, the hint points to an exported consuming function from that module or returning the value. Checker diagnostics show source names for imported types. Run **Magic: Restart Language Server** from the Command Palette if you update your `magic` binary or `magic.lsp.command` setting.

To package or publish for VS Code Marketplace and Open VSX (Cursor, Windsurf, VSCodium):

```bash
npx @vscode/vsce package
npx @vscode/vsce publish
npx ovsx publish magic-lang-0.1.0.vsix -p "$OPEN_VSX_TOKEN"
```

Braces delimit blocks. Press Enter after `{` to indent and type `}` to return to the enclosing level. Indentation has no effect on control flow. Separate statements with newlines and omit semicolons. Conditions in `if` and `while` need no parentheses.

```mg
fn sum_slice(xs: [i32]) -> i64 {
    let mut total: i64 = 0
    for i in range(xs.len()) {
        total = total + i64(xs[i])
    }
    return total
}
```

Run `magic fmt file.mg` once per file. The formatter requires braces and uses four spaces per level. `magic fmt --check file.mg` checks without writing. The compiler requires braces. `magic check` accepts multiple file paths. `magic inspect` groups modules and implementations in braces, shows imported type aliases and argument mutation, and exits cleanly when a reader such as `head` closes the pipe.

Use `magic skill` for a short runnable guide or `magic skill --full` for the reference. Static errors can include a suggested fix in a `hint` field under `--json`. Hover over `map.reserve(total)` or `map.capacity()` for the host Map API. For `std/http` owned handles, use the module’s consuming close or response functions. `std/log` writes JSON records to stderr under `needs { io }`.

Use `magic run file.mg -- arg1 arg2`. Under `needs { io }`, `args()`, `read_stdin()` and `eprint(message)` return `Result` values and `exit(2)` ends the run. Under `needs { fs }`, use `fs_read_text`, `fs_write_text`, `fs_append_text`, `fs_rename` and `fs_exists`. Append syncs the file. File access is unavailable in Wasm. The local Wasmtime host accepts `--stdin` and forwards arguments after `--`. See [log_analyzer_cli.mg](../../examples/log_analyzer_cli.mg) and run `magic skill` for ready-to-use examples.

Both `magic run file.mg` and `magic isolate file.mg` call `main()` without arguments. The `--bench N` mode of `magic run` requires `bench_ledger(n: i64)`. Runtime failures exit with status 1. For structured diagnostics, use `magic isolate file.mg --json` and inspect `code` and `message`. Invalid indices report `runtime_error`. Allocation and fuel limits report `arena_oom` and `fuel_exhausted`.

Native executables run a supported zero-argument `main()` by default. Without a supported `main`, the compiler looks for `entry` and then a benchmark function. For benchmark entry points without command-line argument handling, one decimal `i64` selects the first supported count-taking function in this order  -  `bench_ledger`, `bench_pathfind`, `bench_game_pool`, `bench_binary_trees`, then the default entry. Invalid benchmark counts trap. `magic run --bench N` requires `bench_ledger(n: i64) -> i64` and reports an error if the VM and native results differ.

Structs can refer back to themselves through slices, pools and IDs. A cycle of fields stored directly by value reports `[recursive_layout]`. Native and Wasm store `Option<T>` and `Result<T, E>` inline, with space for one active payload. Use an ID or a slice for recursive links on those targets. The compiler stops after 16 nested specializations of the same generic struct with distinct arguments.

A `match` uses the first matching arm. A wildcard `_` matches every value. Integer patterns must fit the matched value’s type. An out-of-range pattern reports `[literal_out_of_range]`.

All four modes support payload enums like `Buy(str, i64)` in a command, including as a `Result` error. A `match` evaluates its input once. Native and Wasm store a tag and slots for each variant's fields. That layout trades space for simple value semantics. A direct recursive enum or a recursive `Option` chain still needs the VM. A native build reports `[native_unsupported]` (naming the offending capability, type, call, or expression) for an unsupported main program and `[native_entry]` for an invalid entry signature. Functions accept either `-> T needs { ... }` or `needs { ... } -> T` (canonicalized by `magic fmt`), and empty payloads use `void` rather than `()`. The arena checker follows errors returned by `?`, including values stored through a `mut` argument.

Wasm builds need an exportable function. Wasm supports `str`, `StrBuf` and `Map`. File I/O is unavailable on this target. The runtime reserves `memory` and, with `--fuel`, `magic_set_fuel` and `magic_get_fuel`. An export conflict reports `[wasm_export]`. Exceeding the 8 KiB shadow stack traps before allocating a frame.

Use `print(...)` inside a function with `needs { io }` to emit one line on every target. The [routing plugin](../../examples/sandboxed_plugin.mg) keeps the routing rule pure. Its [Wasm host](../../docs/wasm-host.md) checks the `magic.needs.io` declaration and an explicit grant before linking output.

The separate `magic-host` command grants output with `--allow io`. It gives each file a fresh instance. Set `--mem-pages`, `--time-ms` and `--output-bytes` to bound linear memory, execution time and total output. A limit error discards that run’s output and the host continues with the next file.

`xs.push(item)` appends to the same list in the VM, native code and Wasm. Aliases see the new length and elements. An empty list and its aliases share an inferred element type, so pushing a string and then calling `.sum()` through an alias reports `type_mismatch` during checking.

Nonempty slices compare by shared storage and length. Two empty slices compare equal. Maps, pools and string buffers compare by object identity. Struct and option comparisons apply these rules to their fields.

Value arguments are read left to right. A struct value preserves its fields even if a later argument changes the original. A `mut` argument refers to the caller’s variable or field when the callee starts. Struct assignments finish evaluating the new value before replacing the destination.

Keep arena slices and storage that retains them inside their arena. The checker reports `arena_escape` if a function, method, alias or callback can keep a shorter-lived value in an outer variable or collection. It follows possible writes across branches. Copying a scalar out of a temporary slice is safe.

A `void` expression still runs its side effects and checks. Its single value can be stored or compared. A Wasm export takes zero as the only valid `void` argument and returns no WebAssembly result for a `void` return type.

The isolate tracks the live storage of struct and enum fields. Copies share this storage until a field changes. Equality spends fuel on each nested pair it compares.

The test runner evaluates `fake_clock(start_ms)` once before the test body using checked integer arithmetic. An overflow or division by zero fails that test.

`Pool.new(cap)` checks that the capacity fits an unsigned 32-bit slot count before allocating. Negative or oversized values trap and report `arena_oom` in the isolate. A zero-capacity pool is valid and returns `None` on insertion.

In Wasm, strings use UTF-8 bytes in linear memory. An exported `str` packs its byte length in the high 32 bits and its address in the low 32 bits of an `i64`. String literals share the page budget with the stack, arena and heap. If the literals cannot fit, the build reports `[wasm_memory]`. Heap storage lasts for the instance.

`Map.keys()` returns a sorted snapshot in ascending order. String keys sort by UTF-8 bytes. Map increments check the value width. List sums and `parallel_sum` check every running total in input order and trap on overflow.

Closing a `File` closes all its aliases. Closing it again has no effect. Reading or writing a closed file traps. `fs_sync` returns `-1` on a closed file. `fs_read_i64_buf` changes only complete words. Paths containing a zero byte fail to open and `fs_remove` returns `-1` for them. The `--json` output escapes control characters in paths, diagnostics and printed text.

On all four targets, `to_str` and interpolation show struct fields in order and map entries in sorted key order. Formatting a cyclic value or reaching 128 levels of nesting traps. `int_to_str` preserves the full unsigned range.

Loop over `text.lines()` to read LF or CRLF lines without a final empty line. Use `for field in line.split(",") { ... }` for fields, or `line.split(",")[0]` for the first one. Splitting keeps empty fields. An empty separator puts a boundary before and after each Unicode scalar. The loop and first-field forms scan views directly. Assigning `let fields = line.split(",")` builds an ordinary list of string views.

`s.find(" ")` returns a byte position or `-1`. Other methods include `s.trim()`, `s.starts_with("GET ")`, `s.ends_with(".mg")`, `s.contains("/")`, `s.slice(0, end)`, `s.byte_at(i)`, `s.find_byte(10, start)` and `s.concat("!")`. A quoted string works inside interpolation, as in `"file={path.ends_with(".mg")}"`.

Use `s.parse_i64()` for an optional sign followed by ASCII digits. `"-1".parse_i64()` gives `Some(-1)`. Bad syntax, whitespace and overflow give `None`. Use `s.trim().parse_i64()` to accept surrounding whitespace. The older `str_to_int(s)` and `s.to_int()` return `-1` on failure. A declared function named `str_to_int` or `str_contains` takes precedence for free calls. The text methods still use the standard library.

String comparisons use UTF-8 byte order, the same order as `Map.keys()`. `xs.sort()` rearranges numbers, booleans or strings in place. Aliases see the change. NaNs sort last. `rows.sort_by(earlier)` takes a named function such as `fn earlier(a: Row, b: Row) -> bool { return a.score > b.score }` with no capabilities or mutable parameters. Equal elements can change order. Use a `mut` parameter to sort a caller’s list.

Strings use UTF-8 byte offsets. A slice that splits a character replaces the incomplete bytes with U+FFFD. `StrBuf.to_str()` preserves a snapshot across later appends. `str_to_int` accepts a trimmed signed decimal and returns `-1` for invalid input or overflow. `parse_i64` reads a decimal prefix with wrapping arithmetic.

Floating-point arithmetic rounds each operation separately. Converting a float to an integer truncates toward zero, clamps to the target range and maps NaN to zero. With one NaN, `min` and `max` return the other argument. For opposite signed zeros, `min` returns negative zero and `max` returns positive zero.

Release and Wasm use guards on the same unchanged local. A nonzero divisor still needs a signed overflow check if the minimum divided by `-1` is possible. After `x.is_some()` or `x.is_ok()`, `x?` can read the payload directly. A reassignment or a call that may rebind `x` invalidates that fact.

In Wasm, `--fuel N` charges one unit on entry to each emitted function and one per loop iteration. Simple counted loops prepay the unsigned distance only when the range is nonempty. Other loops pay before each iteration. Slice and pool initialization also charges per element. Exhaustion leaves zero fuel. The host can refill the budget with a nonnegative `magic_set_fuel` value. VM instruction counts and Wasm fuel totals differ.

In an isolate, scoped tasks share the caller’s fuel, tracked memory budget and captured output. The VM runs them on one thread in queue order, switching at blocking operations and after 256 task instructions. If every remaining task is blocked, the isolate exits with `runtime_error`.

For typed scratch space use `arena { let mut xs: [i32] = arena.slice(n, 0) }`. Use `xs[i]` and `xs[i] = value` in that scope. A growable list starts with `let mut xs: [i32] = []` and grows with `xs.push(value)`.

Slice bounds checks apply to VM, native dev and release, and Wasm builds. In an isolate, `parallel_map` and `parallel_sum` run in input order and share the caller’s fuel and memory budgets.

To verify contracts, put the Z3 executable on the editor’s `PATH`. Run `z3 --version` in the integrated terminal, then `magic check --no-cache file.mg`. Missing Z3 blocks uncached proofs. Files without proof obligations still work.

All execution modes check `requires` at function entry. Failed preconditions and assertions trap with `assert_failed` in the isolate. Native build output lists verified functions as `proved_fns`. Release and Wasm keep runtime checks unless the MIR optimizer proves that the exact index fits the current slice or the exact arithmetic result fits its integer width. A function’s Z3 status alone never removes checks.

Integer arithmetic checks the declared width, including `abs` and unary minus. Integer overflow, division by zero and signed minimum modulo `-1` trap. The VM reports `runtime_error`.

Contract diagnostics can also identify arithmetic in an unannotated helper. Signed division rounds toward zero. Unsupported proof constructs include mutable calls, `break`, `continue`, recursive expansion and string comparison.

If symbolic execution encounters a floating-point expression, `magic check` reports `unsupported floating-point proof`. The verifier cannot model IEEE 754 rounding, infinities or NaN. A caller that assumes an unverified postcondition also fails verification, even if its own proof was cached. Use runtime `assert` checks in functions without contracts or invariants for floating-point calculations.
