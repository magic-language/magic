pub const MAGIC_SKILL: &str = concat!(r##"# Write a Magic program

Save as `sandboxed_plugin.mg` and run `magic run sandboxed_plugin.mg`. Use `magic --help` or `magic skill --full` for more commands.

```magic
"##, include_str!("../examples/sandboxed_plugin.mg"), r##"```

Use `Name(f: v)`, `let mut xs = [2, 1]`, `let m = {"tea": 2}`. Braces delimit blocks; newlines/`;` end stmts; `//`, `/* */` comments.

## Everyday operations

- `xs.push(3)`, `extend(ys)`, `copy()`, `pop()->Option<T>`, `xs[i]=4`, `xs[a..b]`/`[a..]`/`[..b]`, `for x in xs.view(a,b)` (zero-copy), `len`, `is_empty`, `contains`, `join(",")`, `sort(_by)`.
- Tuples: `(1,"a")`, `p.0`, `let (mut a,_)=p`. `Map`: `set`/`insert`/`add`/`get`/`remove`/`contains(_key)`/`keys`/`values`/`copy`. `Set<T>`: `insert`/`contains`/`remove`/`items`/`copy`/`for`/`==`. `Table<T>`/`Idx<T>`: `add`, `t[id]`, `t[id]=v`, `copy`, `for`, `id.raw()`.
- `for l in t.lines()`, `for p in l.split(",")`, `is_empty`, `as_bytes`, `s[a..b]`, `trim`, `to_lower`, `to_upper`, `replace`, `repeat`, `starts_with`, `ends_with`, `contains`, `find`.
- `"-1".parse_i64()`, `"3.5".parse_f64()`->`Option`. `"..."` literal (`"{}"`), `r#"..."#` raw, `f"k={v}"` interpolates.
- `if c { a } else { b }` & `match x { Pat => e, _ => { s; e } }` (stmt `Pat => { ... }`); `while`, `while let Pat = e { ... }`, `for i in 0..n`/`0..=n`, `break`, `continue`, `defer s`. `+= -= *= /=`, `|>`, `& | ^ << >>`, `wrapping_add/sub/mul`, `to_le_bytes`, `to_bits`/`f32_from_bits`/`f64_from_bits`, `sin`/`cos`/`sqrt`/`abs`/`min`/`max`/`clamp`. `mut x: T` mutates caller.
- `i8..u64 f32 f64 bool str void`. Use `void`/`Ok()` (not `()`) for `Result<void, E>`. Cast `i64(x)`. `bytes_to_str(b)->Result<str, str>`. Overflow, div/0, bad shift/idx trap.

```magic
enum Cmd {
    Buy(str, i64)
    Quit
}

fn describe(cmd: Cmd) -> str {
    return match cmd { Buy(item, qty) => f"{qty} x {item}", Quit => "bye" }
}

test "payload" {
    assert describe(Cmd.Buy("pear", 2)) == "2 x pear"
}
```

Use `import std/{fs,http,json,log,crypto,env,time,proc} as ...`, `import lib/a as a`, `module m { ... }`, `priv fn`, `trait T { fn m(self) -> i64 }`, `impl T for S { ... }`, `fn f<T: A + B>(x: T) -> i64`, `StrBuf.new(64)`, `extern "C" fn` (`needs { ffi }`).

Use `import std/url`, `import std/router`, `import std/ws`, `import std/uuid` and `import std/datetime` for URL handling, routing, WebSocket frames, UUIDv7 and UTC timestamps. For example, `import std/ws` exposes `ws.accept_key`.

## Command line

`magic run app.mg -- arg` forwards args. `?` works in `Result`/`Option` fns and `test`; else `match` `Ok(v)`/`Ok()`/`Err(e)` or `Some(v)`/`None`.

- `io`: `args()`, `read_stdin()`, `stdin_read_line()`, `print`, `eprint`, `exit`, `signal_should_stop()`. `clock`: `now_ms()`, `sleep_ms(ms)`. `env`: `env_get(k)`. `rand`: `rand_bytes(n)`, `rand_u64()`. `exec`: `exec_run(_ex)/spawn/kill/wait`. `net`: `tcp_*`, `http_*`. `async`: `scope`/`spawn` (M:N fibers)/`chan`/`recv_timeout`, `Mutex<T>` (`Mutex.new(v)`, `lock mu as [mut] s{..}`). Pure: `json_encode`/`decode<T>` (`@json("k", default: v)`/`lowercase|UPPERCASE|snake_case`)/`parse_str`/`*`, `sha256_*`, `hmac_sha256*`, `ed25519_*`, `const_time_eq`, `hex_*`, `base64(url)_*`, `url_*`.
- `fs`: `fs_read/write_text(_sync)`, `append_text`, `read/write_bytes`, `create_private`/`write_atomic`/`chmod`, `rename/exists/remove`, `mkdir_all`/`list_dir`/`is_dir`/`stat_size`, `open_rw/pread/pwrite/size/sync/close`. (Host: `fs`/`env`/`net`/`rand`/`exec`/`ffi`.)

## Verify and build

`magic fmt`, `check [f] --json`, `test [p] [-k s] [--list] [--timeout-ms N] [--json]`, `inspect`, `add`/`remove`/`pkg check`. Build: `magic build --release|--dev|--lib|--wasm [f] [-o b] [--link m]`. `isolate f --fuel N --mem-kb K --allow io`. `fuzz "n"(x: i64 in lo..hi)`; `sim f`.

Effects: `needs { ... }`. Contracts: `requires`/`ensures`/`invariant` (Z3; `--no-cache`; site-specific release check elision). SIMD: `u8x16`/`u8x32`/`i64x4`/`f32x4`/`f32x8`/`f64x2`/`fma`/`Mask<N>`; `noalias readonly|mut`. Arenas: `arena { let r: ArenaRef<T> = arena.alloc(v); let xs: [T] = arena.list(cap) }`. `Table`/`Idx`, `Pool`/`Id`, `linear struct`.
"##);

pub const MAGIC_SKILL_FULL: &str = r##"# Magic (.mg) v0.6.0 - Canonical Language & Compiler Reference

## Build a command-line tool

Run with `printf 'one\ntwo\n' | magic run count.mg -- --lines`. A compiled executable takes arguments directly.

```magic
fn count() -> Result<i64, str> needs { io } {
    let options = args()?
    let text = read_stdin()?
    if options.len() == 1 and options[0] == "--lines" {
        return Ok(text.lines().len())
    }
    return Ok(text.len())
}

fn main() needs { io } {
    match count() {
        Ok(n) {
            print(n)
        }
        Err(message) {
            eprint(message)
            exit(2)
        }
    }
}
```

Reads and writes below return `Result<T, str>`. The second column shows the success value. Use `?` inside a function returning `Result<..., str>` or handle both arms with `match`.

| Call | Success | Declare |
| --- | --- | --- |
| `let argv = args()?` | `[str]` excluding the executable | `io` |
| `let input = read_stdin()?` | Remaining UTF-8 text through EOF | `io` |
| `let line = stdin_read_line()?` | `Option<str>`: next line (`\n`/`\r\n` stripped) or `None` on EOF | `io` |
| `eprint("bad input")?` | Bytes written to stderr including newline | `io` |
| `let text = fs_read_text("notes.txt")?` | Entire UTF-8 file | `fs` |
| `fs_write_text("next", text)?` | Bytes written, creating or truncating | `fs` |
| `fs_write_text_sync("next", text)?` | Bytes written and synced (`fsync`), creating or truncating | `fs` |
| `fs_append_text("log", "ok\n")?` | Bytes appended and synced, creating if missing | `fs` |
| `fs_rename("next", "notes.txt")?` | `true` on success | `fs` |
| `let found = fs_exists("notes.txt")?` | `false` if missing, lookup errors return `Err` | `fs` |
| `fs_remove("tmp.txt")` | `i64`: `0` on success, `-1` on failure | `fs` |
| `now_ms()` | `i64` epoch/deterministic test clock in milliseconds | `clock` |

`exit(2)` takes a `u8` and ends the command. `print(a, b)` writes a space between values and one newline. Both require `io`. Use `needs { io, fs }` for both capabilities. See `examples/log_analyzer_cli.mg` for an executable example.

## Work with UTF-8

```magic
fn count_words(text: str) -> Map<str, i64> {
    let counts: Map<str, i64> = {}
    for line in text.lines() {
        for word in line.split(" ") {
            if word != "" {
                counts.add(word, 1)
            }
        }
    }
    return counts
}

test "repeated words" {
    assert count_words("tea  tea\npear").get("tea") == Some(2)
}
```

## Text and sorting

Loop over `text.lines()` to read LF or CRLF lines without a final empty line. Use `for field in line.split(",") { ... }` for fields, or `line.split(",")[0]` for the first one. Splitting keeps empty fields. An empty separator puts a boundary before and after each Unicode scalar. The loop and first-field forms scan views directly. Assigning `let fields = line.split(",")` builds an ordinary list of string views.

`s.find(" ")` returns a byte position or `-1`. Other methods include `s.trim()`, `s.to_lower()`, `s.to_upper()`, `s.replace(from, to)` (returns `s` unchanged if `from == ""`), `s.repeat(n)` (`""` for `n <= 0`, traps on overflow), `s.starts_with("GET ")`, `s.ends_with(".mg")`, `s.contains("/")`, `s.slice(0, end)`, `s.byte_at(i)`, `s.find_byte(10, start)` and `s.concat("!")`. A quoted string works inside f-string interpolation, as in `f"file={path.ends_with(".mg")}"`.

Use `s.parse_i64()` for an optional sign followed by ASCII digits. `"-1".parse_i64()` gives `Some(-1)`. Bad syntax, whitespace and overflow give `None`. Use `s.trim().parse_i64()` to accept surrounding whitespace. The older `str_to_int(s)` and `s.to_int()` return `-1` on failure. A declared function named `str_to_int` or `str_contains` takes precedence for free calls. The text methods still use the standard library.

String comparisons use UTF-8 byte order, the same order as `Map.keys()`. `xs.sort()` rearranges numbers, booleans or strings in place. Aliases see the change. NaNs sort last. `rows.sort_by(earlier)` takes a named function such as `fn earlier(a: Row, b: Row) -> bool { return a.score > b.score }` with no capabilities or mutable parameters. Equal elements can change order. Use a `mut` parameter to sort a caller’s list.

## Readonly, scoped cleanup and effects

A `readonly xs: [i64]` parameter borrows storage for reads. A `noalias readonly xs: [i64]` parameter also requires disjoint storage at the call site. Declare `drop Type(move binding) { ... }` next to a linear struct and consume the binding inside the finalizer. `scoped let value = ...` registers the finalizer alongside `defer` after initialization succeeds.

Declare `effect E { fn op() -> i64 }` and implement it with `impl E for Provider { fn op(self) -> i64 { ... } }`. A helper with `needs { E }` can call `E.op()`. Install a provider with `handle E with provider { ... }` around the operation or helper call. The provider is evaluated once, and nested handlers shadow outer ones. Install handlers inside `main` and spawned tasks.

These forms target the VM and native builds.

## 1. CLI Commands & Flags
- `magic --help` (`-h` or `help`) lists commands. Add `--help` or `-h` to any subcommand for its usage. `magic run` passes arguments after `--` to the program verbatim. `magic --version` (`-V`) prints the compiler version. Start with `examples/sandboxed_plugin.mg`, then try the checked transfer in `examples/verified_ledger.mg`.
- `magic init [dir] [--force]`
  Scaffold `magic.toml`, `main.mg`, and `README.md`.
- `magic init-git` / `magic merge-driver <base> <ours> <theirs>`
  Configure `.gitattributes` (`*.mg merge=magic`) and Git's `merge.magic.driver` for AST-aware commutative 3-way merges of `.mg` files (merging parallel imports, declarations, `impl` methods, `module` items, and tests cleanly while catching true conflicts).
- `magic add <name> --path <dir> | --git <url> [--rev <ref>] | --version <ver> [--registry <url>]`
  Add a dependency to `magic.toml`, fetch git/registry packages into `${MAGIC_HOME:-$HOME/.magic}/cache`, and lock resolved paths/revs/versions with a deterministic SHA-256 content hash of all `.mg` files in `magic.lock`. Uses `MAGIC_REGISTRY_URL` or `https://registry.magic-lang.com` by default (supports local `file://` registries and git repos offline).
- `magic remove <name>`
  Remove a dependency from `magic.toml` and update `magic.lock`.
- `magic pkg check | list | hash <dir>`
  Verify every locked dependency's `.mg` SHA-256 matches `magic.lock` (catching tampered/drifted dependencies), list manifest dependencies, or compute a directory's canonical package SHA-256.
- `magic check [file.mg ...] [--json] [--no-cache]`
  Resolve imports, parse, bidirectional type-check & monomorphize generics (with literal range checks), ownership/linear/region/capability-check, and discharge all Z3 proof obligations. With no path argument, discovers `magic.toml` (or `src/main.mg` / `main.mg`) and checks the project entry plus all `tests/**/*.mg` files. Install Z3 and put `z3` on `PATH` for uncached proofs. Programs without proof obligations do not require a solver.
  Successful proofs in `~/.cache/magic/proofs.cache` are keyed by compiler package version and proof inputs. Parallel builds append new results. `--no-cache` skips cache reads and writes. The compiler reads source and imports on each invocation.
- `magic fmt [--check] <file.mg>`
  Format one file in place with four spaces per level. Format each imported file separately. With `--check` the file stays untouched and the command exits `1` if formatting differs or parsing fails.
- `magic inspect <file.mg> [--color | --no-color] [--no-cache]`
  Human audit view of modules, structs (including generic parameters), enums, `impl` blocks, signatures, capabilities, argument mutation, contracts, loop invariants, proof badges, and tests. Imported types use their source aliases. `magic inspect` groups modules and implementations in braces and exits cleanly when a reader such as `head` closes the pipe.
- `magic test [path_or_dir] [-k <substr>] [--list] [--seed N] [--fuzz-runs R] [--timeout-ms N] [--json] [--no-cache]`
  Verify proofs, lower to Typed MIR, then run all `test "..."` and `fuzz "..."` blocks on Gear 1 with deterministic capability providers. Per-test timeout defaults to `10000` ms (`0` disables timeout). Pass `--json` for a single JSON summary object on stdout. When passed a directory or invoked with no path inside a project, recursively discovers all `*.mg` files (skipping `target/`, `.git/`, `.magic/`). Use `-k <substr>` to filter by test name and `--list` to list discovered `file :: test_name` entries without executing them.
- `magic run <file.mg> [--vm | --bench N | --disasm] [--link <lib>] [--no-cache] [-- program-arguments...]`
  Run a zero-argument `main()` on the VM, benchmark `bench_ledger(n: i64)` on the VM and LLVM release with `--bench N`, or disassemble bytecode with `--disasm`. Missing entries and execution failures exit with status 1.
- `magic build [--dev | --release | --wasm [--fuel N] [--mem-pages P]] [--lib] [--link <lib>] [file.mg] [-o <out>] [--no-cache]`
  Defaults input path to `magic.toml` `entry` (or `src/main.mg` / `main.mg`) when omitted. Links native libraries from `magic.toml` `[link]` (`libs`, `lib_dirs`) and `--link <lib>`. Lower Typed MIR directly to native ELF or WebAssembly 1.0:
  - `--dev` (default): `clang -std=c11 -ffp-contract=off -O0` with full `__builtin_*_overflow` checks and slice bounds checks.
  - `--release`: `clang -std=c11 -ffp-contract=off -O3 -flto` (`-march=x86-64-v3 -s` on Linux x86-64, `-mcpu=native` on ARM64; override arch with `MAGIC_CC_ARCH` or `MAGIC_CC_ARCH=none`) with MIR inlining/SROA, typed slices, scoped bump arena, checked preconditions and integer arithmetic, native `str`/`StrBuf`/seeded open-addressed FNV-1a `Map<K, V>` (`MAGIC_HASH_SEED` for deterministic runs), POSIX buffered `File` I/O (`needs { fs }`), and math builtins (`sqrt`, `sin`, `cos` link `-lm` when used).
  - `--lib` (with `--dev` or `--release`): compile a library-only `.mg` file (with no `main`) via C emission and `clang -c` object compilation. When `-o` is omitted, compiles to a temporary object file, removes it, and reports `ok` with function count and emit/clang timings.
  - `--wasm`: direct zero-dependency WebAssembly 1.0 binary encoder (`src/wasm.rs`, no imports for pure modules), using `src/mir_opt.rs` (function inlining + SROA + constant folding), single-opcode `f64.sqrt`/`f32.sqrt`, and high-accuracy range-reduced IEEE-754 `sin`/`cos`. `priv fn` functions are excluded from Wasm exports. Supports linear memory hard cap (`--mem-pages P`, default `64` = 4 MiB, trapping with `unreachable` on OOM) and optional deterministic fuel metering (`--fuel N`, exporting `magic_set_fuel(i64)` & `magic_get_fuel() -> i64`, with hoisted loop fuel charging for bounded loops). Strings, builders, maps, and pure `json_*` builtins work without imports. Rejects `needs { fs }` and `needs { net }` with `[wasm_capability_denied]`.
- `magic isolate <file.mg> [--fuel N] [--mem-kb K] [--allow cap1,cap2] [--json] [--no-cache]`
  Run a program with VM resource accounting. Use OS isolation for untrusted programs.
  1. **Capability policy gate:** rejects any function or `impl` method whose `needs { ... }` is not a subset of `--allow` (default: pure only) with `[sandbox_capability_denied]`.
  2. **Static safety + Z3 proofs:** full type, linear ownership, region escape, and Z3 contract verification before running a single instruction.
  3. **Tracked memory cap (`--mem-kb K`, default `64`):** limits arena, slice, pool and tracked heap bytes. Exceeding it traps with `[arena_oom]`. Total process memory also includes interpreter and compiler storage.
  4. **Instruction budget (`--fuel N`, default `100000`):** charges VM instructions. Running out of fuel traps with `[fuel_exhausted]`.
  In an isolate, scoped tasks share the caller’s fuel, tracked memory budget and captured output. The VM runs them on one thread in queue order, switching at blocking operations and after 256 task instructions. If every remaining task is blocked, the isolate exits with `runtime_error`.
  Release and Wasm use guards on the same unchanged local. A nonzero divisor still needs a signed overflow check if the minimum divided by `-1` is possible. After `x.is_some()` or `x.is_ok()`, `x?` can read the payload directly. A reassignment or a call that may rebind `x` invalidates that fact.
  In Wasm, `--fuel N` charges one unit on entry to each emitted function and one per loop iteration. Simple counted loops prepay the unsigned distance only when the range is nonempty. Other loops pay before each iteration. Slice and pool initialization also charges per element. Exhaustion leaves zero fuel. The host can refill the budget with a nonnegative `magic_set_fuel` value. VM instruction counts and Wasm fuel totals differ.
  Invalid indexing and wrong entry arity report `[runtime_error]` and exit 1. With `--json`, read the `code` and `message` fields. Slice loads and stores also trap on invalid indices in dev, release, and Wasm builds. In an isolate, `parallel_map` and `parallel_sum` run in input order and share the caller’s fuel and memory budgets.
- `magic skill [--full]`
  Print the embedded slim quick reference (`<= 4,096` bytes) by default, or this full canonical reference with `--full`.

## 2. Lexical & Structural Grammar
- Braces delimit blocks. Indentation has no effect on control flow. Separate statements with newlines or optional `;` (`magic fmt` strips trailing `;`). Supports `//` line comments and nested `/* ... */` block comments. A single statement can sit between braces on one line. Conditions in `if` and `while` need no parentheses. Write `} else if condition {` or `} else {` between branches.
- In `fn main() needs { io } { print("hello") }` the first pair of braces names capabilities and the second contains the body. A map literal uses `{"key": value}`. In a match, write `Some(n) { return n }`, `Some(n) => { return n }`, or `Some(n) => return n` for a single statement. The parser and formatter both require braces.

```magic
fn sum_slice(xs: [i32]) -> i64 {
    let mut total: i64 = 0
    for i in range(xs.len()) {
        total = total + i64(xs[i])
    }
    return total
}
```

- Top-level declarations: `import <path>`, `module <name> { ... }` (exports public names flat into the importing scope; duplicate public function names across imports report `[duplicate_symbol]`), `struct <name>[<T, U>] { ... }`, `linear struct <name>[<T>] { ... }`, `enum <name> { ... }`, `trait <name> { fn method(self, ...) [-> Ret] [needs { ... }] }`, `impl[<T>] [<Trait> for] <StructName>[<T>] { ... }`, `[priv] fn <name>[<T: Trait1 + Trait2>](...) [-> Type] [needs { ... }] { ... }` (also accepts `needs { ... } -> Type`, canonicalized by `magic fmt`), `test "<name>" [with <providers>] { ... }`, `fuzz "<name>"(x: i64 in lo..hi) { ... }`. `priv fn` restricts calls to the defining file/module (`[private_function]` outside), isolates same-name private helpers across files, and omits the function from Wasm exports. Use `void` and `Ok()` (not `()`) for empty payloads such as `Result<void, E>`.
- Generics & Traits: `struct Pair<A, B> { ... }`, `trait Measurable { fn size(self) -> i64 }`, `impl Measurable for Box { ... }`, `impl<T> Stack<T> { ... }` (or `impl Stack<T> { ... }`), `fn double_size<T: Measurable>(x: T) -> i64 { ... }` (multiple bounds with `T: A + B`). Trait impls are statically checked for completeness (`[missing_trait_method]`) and exact parameter/return/capability match (`[trait_signature_mismatch]`). Generic call sites check bounds (`[trait_bound_unsatisfied]`) and monomorphize cleanly to concrete mangled structs & functions (`double_size__Box`) before Z3 verification and Typed MIR lowering — zero vtables and zero dynamic boxing across VM, C11, and Wasm32.
- Struct methods: `impl Foo { ... }` defines methods with `self`, `mut self`, `move self`, or static associated functions (`Foo.new(...)`).
- Multi-file and package-aware imports: `import math`, `import ./math`, or `import lib/pricing` resolves `<path>.mg` relative to the importing file first. Add `as <alias>` (`import lib/alpha as a`, `import lib/beta as b`) for qualified namespace-isolated imports where public functions, structs, and enums are accessed as `a.fn(...)`, `a.Struct(...)`, `a.Struct`, `a.Enum::Variant` / `a.Enum.Variant` / `a.Variant` without cross-module collisions (and `priv fn` remains rejected with `[private_function]`). If not found locally, the compiler walks upward to the nearest `magic.toml`, resolves `<pkg>` to `<dep_root>/lib.mg` (or `src/lib.mg` / `<pkg>.mg`) and `<pkg>/<subpath>` to `<dep_root>/<subpath>.mg` (or `lib/<subpath>.mg`), rejects path traversal (`..` escaping the package root), deduplicates cycles, resolves cross-file enums, and preserves `module` ownership for module-private `linear` structs across all gears and `magic lsp`.
- Safe-boundary C FFI (`extern "C"`): declare `[priv] extern "C" fn name(a: i32, s: str) -> i64` using C ABI types (`i8`..`u64`, `f32`, `f64`, `bool`, `str`, and `void` return; non-ABI types fail with `[ffi_unsupported_type]`). Calling any `extern "C"` function requires `needs { ffi }` on the caller, is rejected in `--wasm` with `[wasm_capability_denied]` and in `magic isolate` unless `--allow ffi`, safely marshals `str` arguments to NUL-terminated `const char *` buffers in native C builds, and links external libraries via `[link] libs = [...]` / `lib_dirs = [...]` in `magic.toml` or `--link <lib>`.
- A `match` uses the first matching arm. A wildcard `_` matches every value. Integer patterns must fit the matched value’s type. An out-of-range pattern reports `[literal_out_of_range]`.
- Untyped numeric literals: integer literals adopt the expected integer type (`i8`..`u64`) from context with compile-time range checking (`let x: u8 = 300` fails with `[literal_out_of_range]`), defaulting to `i64` when unconstrained. Float literals adopt `f32` or `f64` from context, defaulting to `f64`. Distinct typed variables NEVER implicitly coerce (`a_i32 + b_i64` fails with `[type_mismatch]`).
- String literals & interpolation: plain `"..."` strings are strictly literal (braces `{` and `}` are verbatim, so `"{}"` and `"{\"ok\":true}"` need no brace escaping); explicit `f"hello {name}, total={price * qty}"` interpolates expressions via string concatenation + `to_str` (escape literal braces inside `f"..."` with `{{` and `}}`); raw `r"..."` and `r#"..."#` disable both interpolation and backslash escapes.
- Statements: `let [mut] x [: Type] = expr`, `x = expr`, `obj.field = expr`, `xs[i] = expr`, arbitrary nested mutable field/index assignments (`db.tables[i].cells[j] = v`, `db.tables[i].count -= 1`), compound assignment `+= -= *= /=` (variables, struct fields, slice elements, and `s += "abc"` string concat; single target/index evaluation), `if cond { ... }`, `else if cond { ... }`, `else { ... }`, `while cond { ... }`, `while let pat = expr { ... }`, `for item in xs { ... }` (lists and sets), `for i in a..b { ... }` (exclusive), `for i in a..=b { ... }` (inclusive, overflow-safe at MAX), `for i in range(n) { ... }`, `for i in range(start, end) { ... }`, `break`, `continue`, `match expr { ... }`, `arena { ... }`, `scope { ... }`, `spawn fn(args)`, `defer <stmt>` / `defer { ... }` (LIFO cleanup on every block exit: fallthrough, `return`, `?`, `break`, `continue`), `assert expr`, `return [expr]`, `expr`.
- `if` and `match` expressions: `let x = if cond { a } else if cond2 { b } else { c }` requires an `else` branch (`[missing_else]`); `let label = match status { Ok(n) => f"ok:{n}", Err(e) => f"err:{e}" }` (and multi-statement block arms `Ok(n) => { let y = n * 2\n y + 1 }`) must be exhaustive with matching arm types (or diverging `return`/`break`/`continue`), with untyped numeric literal inference across arms.
- Pipe operator `|>`: left-associative `x |> f(a, b)` desugars to `f(x, a, b)`, `x |> f()` and `x |> f` desugar to `f(x)`, and `raw |> trim() |> lines()` chains methods or free functions cleanly.
- Floating-point arithmetic rounds each operation separately. Converting a float to an integer truncates toward zero, clamps to the target range and maps NaN to zero. With one NaN, `min` and `max` return the other argument. For opposite signed zeros, `min` returns negative zero and `max` returns positive zero.
- Integer operations are checked at the declared width. Overflow, integer division or remainder by zero, signed minimum divided by or taken modulo `-1`, `abs` or negation of the signed minimum, and shift amounts `< 0` or `>= bit_width` trap in all four modes. Right shift `>>` is arithmetic on signed integers and logical on unsigned integers. Wasm rejects out-of-range boolean and narrow integer arguments.
- Operators: arithmetic `+ - * / %`, bitwise `& | ^ << >>`, pipe `|>`, unary `-`, comparisons `== != < <= > >=`, short-circuiting boolean `and or not`, implication `=>`, postfix `?`, field `.f`, method `.m(...)`, index `a[i]`, lambdas `|x| expr`.

## 3. Types
- Complete primitives: `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`, `bool`, `str`, `bytes`, `void`.
- Explicit variable-to-variable casts: `i8(x)`, `i16(x)`, `i32(x)`, `i64(x)`, `u8(x)`, `u16(x)`, `u32(x)`, `u64(x)`, `f32(x)`, `f64(x)`. Z3 verifies exact bitwidth bounds for all 8 integer types in proved functions.
- Inline values on VM and native: `value struct Name { ... }` has numeric, bool, value struct or fixed array fields. `[T; N]` is a fixed array with a positive decimal count and at most 65,536 inline bytes. `[value; N]` evaluates the initializer once and copies it into every slot. Fixed arrays and value structs copy by value. Use existing `mut` parameters for in-place updates.
- Lexical views on VM and native: `bytes_view(list)` borrows a `[u8]` as `BytesView`. `str_view(text)` borrows a string as `StrView`. The owner must be a place or a string literal. The backing storage stays frozen until the borrowing block ends. Views use byte offsets, and text slice endpoints must be UTF-8 boundaries. Use `.to_owned()` to return or share the contents.
- View methods: `.len()`, `v[i]`, `.slice(lo, hi)`, `.starts_with(prefix)`, `.ends_with(suffix)`, `.find_byte(byte, start)`, `.split_once(byte)`, `.parse_i64()`, `.to_owned()`, and `BytesView.utf8()`. Equality compares visible bytes. Numeric parsing requires a complete signed decimal token in i64 range.
- Collections, slices, generational pools & channels:
  - `[T]` (or `List<T>`): arena slices `arena.slice(n, init)` / `arena.alloc(n, init)`, list literals `[a, b]`, `xs[i]`, `xs[i] = v`, `for x in xs.view(start, end)` (loop-only zero-copy subrange iteration with a single upfront bounds check; rejects calling `.view` outside `for` with `[view_loop_only]` and rejects mutating `xs` inside the loop with `[cannot_mutate_viewed]`), `.len()`, `.is_empty()`, `.push(x)`, `.extend(other)` (bulk append; safe for self-extension `xs.extend(xs)`), `.copy()` (independent shallow heap copy; scalar arena slices copy safely out of `arena`), `.pop() -> Option<T>`, `.contains(val) -> bool`, `.join(sep) -> str` (for `[str]`), `.map(f)`, `.filter(f)`, `.any(f)`, `.sum()`.
  - `Table<T>` & `Idx<T>`: append-only contiguous growable typed slab storage indexed by compact 4-byte `u32` handles across VM, C11, and Wasm32 (ideal for recursive ASTs, IRs, and graphs without `Option` noise or fixed capacities).
    - `Table.new()` / `Table<T>.new()` (rejects `linear` types with `[linear_in_table]` and arena-scoped values with `[arena_escape]`).
    - `t.add(val) -> Idx<T>` (appends to contiguous storage; traps cleanly at `u32::MAX`).
    - `t[idx] -> T` (direct O(1) bounds-checked read; cross-type `table_a[idx_b]` fails with `[type_mismatch]`).
    - `t[idx] = val` (O(1) bounds-checked in-place update; requires mutable `t`).
    - `t.len() -> i64`, `t.is_empty() -> bool`, `t.copy() -> Table<T>` (independent shallow snapshot), `for item in t`, structural `==`/`!=`, and `Channel`/`Mutex` deep-clone.
    - `Idx<T>` is copyable (4 bytes, allowed in recursive `enum`/`struct`), supports `==`/`!=`, displays as `Idx(n)`, works as a `Map`/`Set` key, and provides `.raw() -> u32`.
  - `Pool<T>` & `Id<T>`: fixed-capacity generational arena for safe long-lived state without GC or lifetimes across VM, C11, and Wasm32.
    - `Pool.new(cap)` / `Pool<T>.new(cap)` (respects isolate `--mem-kb` and Wasm `--mem-pages` hard caps).
    - `pool.insert(val) -> Option<Id<T>>` (reuses freed slots with bumped generation; returns `None` when full).
    - `pool.get(id) -> Option<T>` (`Some(val)` only if live and generation matches; `None` on stale handles).
    - `pool.set(id, val) -> bool` (updates live slot in place; `false` if stale).
    - `pool.remove(id) -> Option<T>` (frees slot, bumps generation, returns removed value).
    - `pool.len() -> i64`, `pool.cap() -> i64`, `id.index -> i64`, `id.gen -> i64`, `id1 == id2`.
  - `Map<K, V>`: `Map.new()`, `map_new()`, `{}` or `{k: v}`, `.set(k, v)` / `.insert(k, v)`, `.add(k, delta)` (single-probe checked increment for integer values), `map_add(m, k, delta)`, `.get(k) -> Option<V>`, `.contains(k)` / `.contains_key(k) -> bool`, `.remove(k)`, `.reserve(total: i64) -> Result<bool, str>`, `.capacity() -> i64`, `.len() -> i64`, `.is_empty() -> bool`, `.keys() -> [K]`, `.values() -> [V]` (sorted by ascending key), `.copy() -> Map<K, V>` (independent shallow copy). On the VM and native targets, reserve sets a minimum total capacity without changing entries or length. Capacity counts the entries that fit without growth. Aliases share the reservation. Compiled natively in C11 as an open-addressed FNV-1a hash table.
  - `Set<T>`: `Set.new()` / `Set<T>.new()` over any hashable key type (`i8`..`u64`, `bool`, `str`, `Idx<T>`), `.insert(v) -> bool` (single-probe; `true` if newly inserted, `false` if already present), `.contains(v) -> bool`, `.remove(v) -> bool`, `.len() -> i64`, `.is_empty() -> bool`, `.items() -> [T]` (deterministic ascending order matching `Map.keys()`), `.copy() -> Set<T>`, `for x in s`, structural `==`/`!=`, and `Channel`/`Mutex` deep-clone across VM, C11, and Wasm32.
  - Exact binary bit & little-endian helpers (pure, 0 capabilities, VM + C11 + Wasm32 parity): `u32.to_le_bytes()`, `u64.to_le_bytes()`, `i32.to_le_bytes()`, `i64.to_le_bytes()`, `f32.to_le_bytes()`, `f64.to_le_bytes()` returning `[u8]`; `f32.to_bits() -> u32`, `f64.to_bits() -> u64`, `f32_from_bits(bits: u32) -> f32`, `f64_from_bits(bits: u64) -> f64`.
  - Native executables run a supported zero-argument `main()` by default. Without a supported `main`, the compiler looks for `entry` and then a benchmark function. For benchmark entry points without command-line argument handling, one decimal `i64` selects the first supported count-taking function in this order — `bench_ledger`, `bench_pathfind`, `bench_game_pool`, `bench_binary_trees`, then the default entry. Invalid benchmark counts trap. `magic run --bench N` requires `bench_ledger(n: i64) -> i64` and reports an error if the VM and native results differ.
  - Structs can refer back to themselves through slices, pools and IDs. A cycle of fields stored directly by value reports `[recursive_layout]`. Native and Wasm store `Option<T>` and `Result<T, E>` inline, with space for one active payload. Use an ID or a slice for recursive links on those targets. The compiler stops after 16 nested specializations of the same generic struct with distinct arguments.
  - Native and Wasm support `Result<T, E>` when both payload types can be compiled. Payload enums such as `Cmd.Buy("tea", 2)` work on all four targets, including as Result errors. Native and Wasm need an inline layout. Use a slice or an `Id` for recursive links. Native builds can report `[native_unsupported]` or `[native_entry]`. The arena checker follows errors returned by `?`, including values stored through a `mut` argument.
  - Wasm builds need an exportable function. The runtime reserves `memory` and, with `--fuel`, `magic_set_fuel` and `magic_get_fuel`. An export conflict reports `[wasm_export]`. Exceeding the 8 KiB shadow stack traps before allocating a frame.
  - `xs.push(item)` appends to the same list in the VM, native code and Wasm. Aliases see the new length and elements. An empty list and its aliases share an inferred element type, so pushing a string and then calling `.sum()` through an alias reports `type_mismatch` during checking.
  - Nonempty slices compare by shared storage and length. Two empty slices compare equal. Maps, pools and string buffers compare by object identity. Struct and option comparisons apply these rules to their fields.
  - Value arguments are read left to right. A struct value preserves its fields even if a later argument changes the original. A `mut` argument refers to the caller’s variable or field when the callee starts. Struct assignments finish evaluating the new value before replacing the destination.
  - Keep arena slices and storage that retains them inside their arena. The checker reports `arena_escape` if a function, method, alias or callback can keep a shorter-lived value in an outer variable or collection. It follows possible writes across branches. Copying a scalar out of a temporary slice is safe.
  - A `void` expression still runs its side effects and checks. Its single value can be stored or compared. A Wasm export takes zero as the only valid `void` argument and returns no WebAssembly result for a `void` return type.
  - The isolate tracks the live storage of struct and enum fields. Copies share this storage until a field changes. Equality spends fuel on each nested pair it compares.
  - The test runner evaluates `fake_clock(start_ms)` once before the test body using checked integer arithmetic. An overflow or division by zero fails that test.
  - `Pool.new(cap)` checks that the capacity fits an unsigned 32-bit slot count before allocating. Negative or oversized values trap and report `arena_oom` in the isolate. A zero-capacity pool is valid and returns `None` on insertion.
  - In Wasm, strings use UTF-8 bytes in linear memory. An exported `str` packs its byte length in the high 32 bits and its address in the low 32 bits of an `i64`. String literals share the page budget with the stack, arena and heap. If the literals cannot fit, the build reports `[wasm_memory]`. Heap storage lasts for the instance.
  - `Map.keys()` returns a sorted snapshot in ascending order. String keys sort by UTF-8 bytes. Map increments check the value width. List sums and `parallel_sum` check every running total in input order and trap on overflow.
  - On all four targets, `to_str` and interpolation show struct fields in order and map entries in sorted key order. Formatting a cyclic value or reaching 128 levels of nesting traps. `int_to_str` preserves the full unsigned range.
  - Strings use UTF-8 byte offsets. A slice that splits a character replaces the incomplete bytes with U+FFFD. `StrBuf.to_str()` preserves a snapshot across later appends. `str_to_int` accepts a trimmed signed decimal and returns `-1` for invalid input or overflow. `parse_i64` reads a decimal prefix with wrapping arithmetic.
  - `StrBuf`: growable string builder (`StrBuf.new(cap)`, `.push(s)`, `.push_i64(n)`, `.push_byte(b)`, `.to_str() -> str`, `.len() -> i64`).
  - String and math builtins on all four targets: `str_len(s)`, `s.is_empty()`, `s.as_bytes()`, `s.parse_f64() -> Option<f64>`, `str_byte_at(s, i) -> i64`, `str_find_byte(s, b, start) -> i64`, `str_slice(s, start, end) -> str` (also `s[a..b]`, `s[a..]`, `s[..b]`), `str_join(parts: [str], sep: str) -> str`, `str_eq`, `str_contains`, `str_starts_with`, `str_find`, `str_trim`, `str_concat`, `s.to_lower()`, `s.to_upper()`, `s.replace(from, to)`, `s.repeat(n)`, `parse_i64(s) -> i64`, `fmt_f64(x, decimals) -> str`, `wrapping_add(a, b)`, `wrapping_sub(a, b)`, `wrapping_mul(a, b)` (non-trapping 2's-complement wrap on `i32`/`i64`/`u32`/`u64`), `sqrt(x)`, `sin(x: f64) -> f64`, `cos(x: f64) -> f64`, `clamp(x, lo, hi)` (polymorphic numeric), `abs(x)`, `abs_f64(x)`, `min(a, b)`, `max(a, b)`, `min_f64(a, b)`, `max_f64(a, b)`.
  - Embedded `std/*` virtual modules (work identically on CLI, LSP, and browser `magic_compiler.wasm`, with dead-code pruning so unused stdlib functions add zero Wasm/C bloat): `import std/fs as fs` (including `chmod`, `create_private`, `write_atomic`), `import std/http as http` (`http.Request` with `.header(name)`, `.respond`, `.respond_text`, `.respond_json`; `http.Response`; `http.SseEvent`; `http.StreamResponse` with `.header(name)`, `.read_chunk(max_bytes, timeout_ms)`, `.next_sse(timeout_ms)`, `.close()`; `listen`, `local_port`, `accept`, `accept_timeout`, `serve`, `close`, `request`, `get`, `post`, `open_stream`), `import std/log as log` (`write`), `import std/json as json` (`valid`, `escape`, `parse_str`, `get_*`, `array_items`, `encode`, `decode<T>`), `import std/crypto as crypto`, `import std/env as env` (`env.get`), `import std/time as time` (`now_ms`, `clock_us`, `sleep_ms`), `import std/proc as proc` (`proc.Output`, `run`, `spawn`, `kill`, `wait`). All existing flat builtins remain 100% supported.
  - Pure web and timestamp modules use their names as default namespaces. Use `import std/url` for URL, form and cookie handling, `import std/router` for route matching and HTTP policy, `import std/ws` for WebSocket handshakes and frames, `import std/uuid` for UUIDv7, and `import std/datetime` for RFC 3339 and UTC conversion.
  - `std/http` also provides opaque linear `Listener` and `Connection` handles. Use `listen_owned`, `port_owned`, `accept_owned` and `path_owned`. Finish with `close_listener(move listener)`, `close_connection(move conn)` or `respond_owned(move conn, status, content_type, body)`. The owned calls require `net`.
  - `import std/log as log` provides `log.write(level, event, fields: Map<str, str>) -> Result<i64, str> needs { io }`. It writes and flushes one compact JSON line to stderr and returns the number of UTF-8 bytes including LF. Levels are `debug`, `info`, `warn` and `error`. Field keys are sorted.
  - Tuples `(T, U, ...)` (2+ elements) with literals `(lo, hi)`, indexing `p.0`, `p.1`, `p.0.1`, and destructuring `let (a, mut b, _) = expr` have full parity across VM, Native C (with Perceus RC), and Wasm32.
  - List slicing `xs[a..b]`, `xs[a..]`, `xs[..b]` returns a newly allocated `[T]` slice copy (retaining managed elements under Perceus RC) and traps with bounds check on `a < 0`, `a > len`, `b < a`, or `b > len`.
  - Closing a `File` closes all its aliases. Closing it again has no effect. Reading or writing a closed file traps. `fs_sync` returns `-1` on a closed file. `fs_read_i64_buf` changes only complete words. Paths containing a zero byte fail to open and `fs_remove` returns `-1` for them (`0` on success). The `--json` output escapes control characters in paths, diagnostics and printed text.
  - `File` (`needs { fs }` — rejected by `magic isolate` unless `--allow fs` and always rejected by `--wasm` with `[wasm_capability_denied]`): `fs_read_bytes(path: str) -> Result<[u8], str>`, `fs_write_bytes(path: str, data: [u8]) -> Result<i64, str>`, `fs_create_private(path: str, data: [u8]) -> Result<i64, str>` (atomic `0600` temp file + `fsync` + `rename`), `fs_write_atomic(path: str, data: [u8]) -> Result<i64, str>` (atomic `0644` temp file + `fsync` + `rename`), `fs_chmod(path: str, mode: i64) -> Result<bool, str>`, `fs_mkdir_all(path: str) -> Result<bool, str>`, `fs_list_dir(path: str) -> Result<[str], str>` (sorted, excluding `.`/`..`), `fs_is_dir(path: str) -> bool`, `fs_stat_size(path: str) -> Result<i64, str>`, `fs_open_rw(path: str) -> Result<File, str>` (`O_RDWR | O_CREAT` without truncating), `fs_pread(f: File, offset: i64, len: i64) -> Result<[u8], str>`, `fs_pwrite(f: File, offset: i64, data: [u8]) -> Result<i64, str>`, `fs_size(f: File) -> Result<i64, str>`, `fs_open_write(path) -> File`, `fs_open_read(path) -> File`, `fs_write_i64_buf(f, buf: [i64], count: i64) -> i64`, `fs_read_i64_buf(f, buf: [i64], max_count: i64) -> i64`, `fs_sync(f) -> i64` (real `fsync`), `fs_close(f)`, `fs_remove(path) -> i64` (`0` on success, `-1` on failure). Pure byte helpers (0 capabilities, full VM + Native + Wasm parity): `str_to_bytes(s: str) -> [u8]`, `bytes_to_str(b: [u8]) -> Result<str, str>` (validates UTF-8; returns `Err("invalid utf-8")` on invalid bytes).
  - `env` (`needs { env }` — rejected by `magic isolate` unless `--allow env` and always rejected by `--wasm` with `[wasm_capability_denied]`): `env_get(key: str) -> Option<str>`.
  - `rand` (`needs { rand }` — host-only, rejected by `--wasm` with `[wasm_capability_denied]` and `magic isolate` unless `--allow rand`; in `test` blocks use `with rand` or `with rand(seed)`): `rand_bytes(n: i64) -> Result<[u8], str>` (`0..=1048576`), `rand_u64() -> u64`.
  - `exec` (`needs { exec }` — host-only, rejected by `--wasm` with `[wasm_capability_denied]` and `magic isolate` unless `--allow exec`; in `test` blocks use `with exec`): `exec_run(cmd: str, args: [str], stdin_text: str, timeout_ms: i64) -> Result<(i64, str, str), str>`, `exec_run_ex(cmd: str, args: [str], cwd: str, env_map: Map<str, str>, stdin_text: str, timeout_ms: i64) -> Result<(i64, str, str), str>` (16 MiB per-stream cap, process-group `SIGKILL` on timeout), `exec_spawn(cmd: str, args: [str], cwd: str, env_map: Map<str, str>, clean_env: bool, stdin_text: str) -> Result<i64, str>`, `exec_kill(handle: i64) -> bool` (thread-safe process-group `SIGKILL`), `exec_wait(handle: i64, timeout_ms: i64, max_bytes: i64) -> Result<(i64, str, str), str>` (`Err("timeout")` / `Err("cancelled")`, `<= 0` defaults to 16 MiB).
  - Pure crypto & encodings (0 capabilities; 100% parity across VM, `--dev`, `--release`, and `--wasm`): `sha256_bytes(data: [u8]) -> [u8]`, `sha256_hex(s: str) -> str`, `hmac_sha256(key: [u8], msg: [u8]) -> [u8]`, `hmac_sha256_hex(key: str, msg: str) -> str`, `const_time_eq(a: str, b: str) -> bool`, `ed25519_public_key(seed: [u8]) -> Result<[u8], str>`, `ed25519_sign(seed: [u8], msg: [u8]) -> Result<[u8], str>`, `ed25519_verify(pubkey: [u8], msg: [u8], sig: [u8]) -> bool`, `hex_encode(data: [u8]) -> str`, `hex_decode(s: str) -> Result<[u8], str>`, `base64_encode(data: [u8]) -> str`, `base64_decode(s: str) -> Result<[u8], str>`, `base64url_encode(data: [u8]) -> str`, `base64url_decode(s: str) -> Result<[u8], str>`, `url_encode(s: str) -> str`, `url_decode(s: str) -> Result<str, str>`.
  - `clock` (`needs { clock }`): `now_ms() -> i64` (epoch or deterministic `fake_clock` milliseconds), `sleep_ms(ms: i64)` (real sleep; advances `fake_clock` in `test` blocks), `clock_us() -> i64`.
  - Signals (`needs { io }`, host-only): `signal_should_stop() -> bool` (installs `SIGINT`/`SIGTERM` handler once and returns `true` after a stop signal arrives).
  - HTTP servers (`needs { net }`): `http.default_config()` supplies a 16 MiB body limit, 10 second read budget, 5 second write budget, 30 second idle budget and 1024 simultaneous sockets. Use `http.listen_with(addr, config)` to set limits per listener, `http.next(srv)` to accept a complete exchange in a worker and `http.shutdown(srv, grace_ms)` to drain before `http.close(srv)`. Chunked responses started with `http_stream_start_keep_alive(conn, status, content_type)` can reuse HTTP/1.1 connections after `http_stream_end(conn)`.
  - Context cancellation: `ctx_background()` returns the permanent root. Use `ctx_with_cancel(parent)` or `ctx_with_timeout(parent, ms)` to create a child. `ctx_cancel`, `ctx_is_done` and `ctx_err` need `async`. Timeouts, `ctx_remaining_ms` and `sleep_ctx` also need `clock`. Pass a context to `chan_recv_ctx`, `chan_send_ctx`, `tcp_connect_ctx`, `tcp_read_ctx` or `http_request_ctx`. The network operations need `async` and `net`. `http_req_context(conn)` and `req.context()` share the lifetime of the inbound exchange.
  - Raw TCP & HTTP/HTTPS Server & Client (`needs { net }` — VM and Native `--dev`/`--release`; rejected by `magic isolate` unless `--allow net` and always rejected by `--wasm` with `[wasm_capability_denied]`): `tcp_connect(addr: str) -> Result<i64, str>`, `tcp_read(conn: i64, max_bytes: i64) -> Result<[u8], str>`, `tcp_write(conn: i64, data: [u8]) -> Result<i64, str>`, `tcp_set_timeout(conn: i64, ms: i64) -> Result<bool, str>`, `tcp_close(conn: i64)`, `http_listen(addr: str) -> Result<i64, str>` (supports `"127.0.0.1:0"`, sets `SO_REUSEADDR` and `FD_CLOEXEC`), `http_local_port(srv: i64) -> Result<i64, str>`, `http_accept(srv: i64) -> Result<i64, str>` (accepts arbitrary binary request bodies), `http_accept_timeout(srv: i64, timeout_ms: i64) -> Result<Option<i64>, str>` (polls up to `timeout_ms`; `Ok(None)` on timeout/signal; ignores empty speculative preconnect closes), `http_req_method(conn: i64) -> str`, `http_req_path(conn: i64) -> str`, `http_req_query(conn: i64) -> str`, `http_req_body(conn: i64) -> str` (UTF-8 lossy if binary), `http_req_body_bytes(conn: i64) -> [u8]` (lossless raw body bytes), `http_req_header(conn: i64, name: str) -> str` (case-insensitive), `http_req_headers(conn: i64) -> Map<str, str>` (lowercased keys), `http_respond(conn: i64, status: i64, content_type: str, body: str) -> Result<i64, str>`, `http_respond_bytes(conn: i64, status: i64, content_type: str, body: [u8]) -> Result<i64, str>`, `http_respond_full(conn: i64, status: i64, headers: Map<str, str>, body: [u8]) -> Result<i64, str>`, `http_stream_start(conn: i64, status: i64, content_type: str) -> Result<bool, str>`, `http_stream_write(conn: i64, chunk: str) -> Result<i64, str>`, `http_stream_end(conn: i64)`, `http_close(srv: i64)`, `http_get(url: str) -> Result<str, str>`, `http_post(url: str, content_type: str, body: str) -> Result<str, str>`, `http_request(method: str, url: str, headers: Map<str, str>, body: str) -> Result<(i64, Map<str, str>, str), str>`, `http_request_timeout(method: str, url: str, headers: Map<str, str>, body: str, timeout_ms: i64) -> Result<(i64, Map<str, str>, str), str>` (HTTP & HTTPS with SNI + cert verification and end-to-end deadline; `<= 0` defaults to 30000ms), `http_client_open(method: str, url: str, headers: Map<str, str>, body: str, timeout_ms: i64) -> Result<(i64, i64, Map<str, str>), str>` (streaming HTTP/HTTPS client returning `(handle, status, headers)` with incremental chunked/Content-Length/EOF decoding), `http_client_read(handle: i64, max_bytes: i64, timeout_ms: i64) -> Result<[u8], str>` (returns immediately on >= 1 decoded byte, `Ok([])` on clean EOF, `Err("timeout")` without closing stream), `http_client_close(handle: i64)` (idempotent close). See `examples/http_service.mg`.
  - Pure RFC-8259 JSON stdlib (no capabilities required; 100% parity across VM, `--dev`, `--release`, and `--wasm`): `json_valid(s: str) -> bool`, `json_get_str(obj: str, key: str) -> Result<str, str>`, `json_get_i64(obj: str, key: str) -> Result<i64, str>`, `json_get_bool(obj: str, key: str) -> Result<bool, str>`, `json_get_raw(obj: str, key: str) -> Result<str, str>`, `json_array_items(arr: str) -> Result<[str], str>`, `json_escape(s: str) -> str`, `json_parse_str(raw: str) -> Result<str, str>`, `json_encode(val: T) -> str` (scalars, `str`, unit `enum` with optional `@json(lowercase|UPPERCASE|snake_case)`, `Option<T>`, `[T]`, sorted `Map<str, V>`, and `struct` with optional `@json("wire", default: expr)` field tags), `json_decode<T>(s: str) -> Result<T, str>` (strict types, missing-field defaults, `Option<U>` absent/`null` -> `None`, and nested path diagnostics like `pipeline.jobs[1].timeout_ms: expected integer`). Raw non-interpolated strings: `r"..."` and `r#"..."#`.
  - `chan<T>` / `Chan<T>` / `Channel<T>` (`chan(cap)` / `chan_new(cap)` with bidirectional type inference from struct fields/returns/args/annotations, `send(ch, val)`, `recv(ch)`, `recv_timeout(ch, timeout_ms: i64) -> Option<T>`), `Mutex<T>` (`Mutex.new(val)` / `mutex_new(val)`, safe to pass into `spawn`, accessed via scoped `lock mu as [mut] s { ... }` as statement or expression; auto-unlocks on fallthrough/`return`/`?`/`break`/`continue`, rejects nested locks on the same target with `[mutex_reentrant_lock]`, rejects direct or transitive suspending ops — network I/O, channels, `sleep_ms`, subprocess waits, `scope`/`spawn`, and `extern "C"` FFI — inside `lock` with `[suspend_in_lock]`, rejects linear payloads with `[linear_in_mutex]`, and automatically deep-clones mutable collections crossing the lock boundary so interior storage can never alias or race), `scope { spawn ... }` (`needs { async }`, green tasks in the VM, work-stealing fibers on a pthread pool by default on native Linux x86-64, and a pthread per task on fallback builds, rejected by `--wasm` with `[wasm_unsupported]`). Declarations are public by default (use `priv` for module-private; `needs` is contextual and valid as an identifier).
- Built-in error & optional types: `Result<T, E>` (`Ok(v)`, `Err(e)`), `Option<T>` (`Some(v)`, `None`).
- User-defined: `struct Name[<T>] { ... }`, `linear struct Name[<T>] { ... }`, `enum Name { ... }`, `impl[<T>] Name[<T>] { ... }`.

## 4. Ownership, Mutability, Linear Types, Arenas & Capabilities
- `mut` parameters: `fn relax(mut dist: [i32], mut heap: MinHeap)` or `fn push(mut self, ...)` mutates the caller's value in place (compiled to `T *` pointers in C11, shadow-stack pointers in Wasm32, and copy-back in VM). Passing the same variable to two `mut` parameters simultaneously is rejected with `[mut_alias]`.
- `linear struct`: Values of a linear struct MUST be consumed exactly once on every control-flow path (via `move` to a consuming parameter, `consume(move x)`, or `return`).
- `move`: Parameters taking ownership of a linear type MUST be annotated `move x: Hold`, and every call site MUST explicitly write `move x`.
- Module encapsulation: `consume(move x)` may ONLY be called inside the `module` that defines the `linear struct`.
- `arena { ... }`: Enters a scoped zero-syscall bump-allocation region (`arena.slice(n, init)`, `arena.alloc(n, init)`, `arena_bytes(s)`). Arena-allocated slices, `bytes`, or structs containing them CANNOT escape the `arena { ... }` block (`[arena_escape]`).
- For typed scratch space use `arena { let mut xs: [i32] = arena.slice(n, 0) }`. Use `xs[i]` and `xs[i] = value` in that scope. A growable list starts with `let mut xs: [i32] = []` and grows with `xs.push(value)`.
- `needs { ... }`: Pure by default. Capabilities: `io`, `clock`, `env`, `fs`, `net`, `rand`, `exec`, `ffi`, `async`, `par`. Unused declared capabilities emit a non-fatal `warning[unused_need]` in `magic check` (stderr in text mode and `"warnings"` in `--json`).
- Optimization barrier: `black_box(x)` (all 10 numeric types).
- Use `print(...)` with `needs { io }` for output on all four targets. In Wasm it makes one line call per print, import `1` from `magic.v1`. The existing numeric `host_log(x: i64)` uses `env.host_log`. Imports appear only when used. A host must check the `magic.needs.io` marker for `main` and independently grant `io` before linking either import. See `examples/sandboxed_plugin.mg`.
- For reviewed Wasm programs, set `WASMTIME_DIR` to the Wasmtime C API directory, run `make -C host` and use `target/magic-host --allow io --mem-pages 64 --time-ms 100 --output-bytes 65536 app.wasm`. Each file gets a fresh instance. The time limit starts after compilation. Limit errors discard that run's output and the host continues with the next file. Wasm allocation traps set `magic.oom` for diagnostics.

## 5. Formal Verification (`requires`, `ensures`, `invariant`, `old`, `forall`/`exists`)
- Place `requires <bool_expr>` and `ensures <bool_expr>` at the top of a `fn` body; `result` refers to the return value in `ensures`, and `old(expr)` evaluates against the function's entry pre-state (valid only in `ensures`; `mut` params refer to post-state in `ensures`).
- Place `invariant <bool_expr>` at the top of `while` or `for i in lo..hi` loops (small constant ranges `<= 16` also unroll automatically) or inside `struct` definitions (`struct Account { balance: i64; invariant balance >= 0 }`).
- Bounded quantifiers `forall i in lo..hi { cond }` and `exists i in lo..hi { cond }` (and inclusive `lo..=hi`) lower to Z3 quantifiers in proofs and to loops at runtime.
- Z3 models stateful `mut` field/index mutation, `mut` helper calls, slices `[T]` (SMT arrays with bounds obligations and `.push`), enums/`Option`/`Result`/`match`/`?`/`.unwrap_or`, tuples, bitwise `& | ^ << >>` (with shift-range checks), `wrapping_add/sub/mul`, exact integer overflow bounds, division/remainder by zero, and conversion ranges. Signed division truncates toward zero and signed remainder follows the dividend.
- If symbolic execution encounters a floating-point expression, `magic check` reports `unsupported floating-point proof`. A caller that assumes an unverified postcondition also fails verification, even if its own proof was cached.
- Loop `break` or `continue`, recursive expansion and string comparison can cause an unsupported proof diagnostic. Unverified code can still use these constructs. Per-obligation Z3 timeout defaults to 5000 ms (`MAGIC_Z3_TIMEOUT_MS`).
- Gradual verification boundary: proved functions are cached by content hash in `~/.cache/magic/proofs.cache` and counted as `proved_fns` in native build output. Function entry checks `requires` (including `forall`/`exists`) and `struct` invariants at runtime across VM, `--dev`, `--release`, and `--wasm`, so unverified callers cannot silently violate verified contracts. A failed precondition or assertion traps in all four modes and reports `assert_failed` in an isolate. Release and Wasm keep runtime checks unless the MIR optimizer proves that the exact index fits the current slice or the exact arithmetic result fits its integer width. A function’s Z3 status alone never removes checks.

## 6. Error Propagation (`?`, `Result`, `Option`) & Deterministic Testing (`test`)
- Postfix `?` unwraps `Ok(v)` / `Ok()` / `Some(v)` and early-returns `Err(e)` / `None` (running active `defer` statements in LIFO order and unwinding active `arena { ... }` and `scope { ... }` blocks). `?` also works directly inside `test` blocks, failing the test with the `Err` value or `None`.
- `test "description" [with fake_clock(start_ms), capture_io, fs, env, net, rand[(seed)], exec, async, par] { ... }` runs deterministic tests with captured `io` and `assert`.

## Further examples

```magic
enum ParseErr {
    Empty
    BadNum
}

fn nonneg(x: i64) -> i64 {
    ensures result >= 0
    return if x < 0 { 0 } else { x }
}

fn arena_sum(n: i64) -> i64 {
    arena {
        let xs = arena.slice(n, 1)
        let mut s: i64 = 0
        for i in 0..xs.len() {
            s += xs[i]
        }
        return s
    }
}

fn parse_pos(s: str) -> Result<i64, ParseErr> {
    let t = s.trim()
    if t.len() == 0 {
        return Err(ParseErr.Empty)
    }
    match t.parse_i64() {
        Some(v) {
            return Ok(nonneg(v))
        }
        None {
            return Err(ParseErr.BadNum)
        }
    }
}

fn add_strs(a: str, b: str) -> Result<i64, ParseErr> {
    return Ok(parse_pos(a)? + parse_pos(b)?)
}

test "contract arena result" {
    assert arena_sum(4) == 4
    assert add_strs(" 12 ", "30") == Ok(42)
    assert add_strs("", "3") == Err(ParseErr.Empty)
}
```

```magic
module tickets {
    linear struct Token {
        id: i32
    }

    fn issue(id: i32) -> Token {
        return Token(id: id)
    }

    fn redeem(move tok: Token) -> i32 {
        let id = tok.id
        consume(move tok)
        return id
    }
}

fn main() needs { io } {
    let tok = issue(7)
    print(f"id={redeem(move tok)}")
}
```

### Concurrent HTTP JSON Service

```magic
import std/http as http
import std/json as json

@json(lowercase)
enum Status {
    Open
    Done
}

struct CreateTask {
    title: str
    @json("status", default: Status.Open)
    status: Status
}

struct Task {
    id: i64
    title: str
    status: Status
}

struct AppState {
    next_id: i64
    tasks: [Task]
}

fn add_task(state: Mutex<AppState>, input: CreateTask) -> Task {
    lock state as mut s {
        s.next_id += 1
        let t = Task(id: s.next_id, title: input.title, status: input.status)
        s.tasks.push(t)
        return t
    }
}

fn worker(ch: chan<Option<http.Request>>, state: Mutex<AppState>) needs { net, async } {
    while true {
        match recv(ch) {
            Some(req) {
                if req.method == "POST" and req.path == "/tasks" {
                    match json.decode<CreateTask>(req.body) {
                        Ok(input) {
                            let _ = req.respond_json(201, json.encode(add_task(state, input)))
                        }
                        Err(e) {
                            let _ = req.respond_text(400, e)
                        }
                    }
                } else if req.method == "GET" and req.path == "/tasks" {
                    let items = lock state as s { s.tasks }
                    let _ = req.respond_json(200, json.encode(items))
                } else {
                    let _ = req.respond_text(404, "not found")
                }
            }
            None {
                return
            }
        }
    }
}

fn serve_app(addr: str) -> Result<i64, str> needs { net, io, async } {
    let srv = http.listen(addr)?
    defer http.close(srv)
    let state = Mutex.new(AppState(next_id: 0, tasks: []))
    let ch: chan<Option<http.Request>> = chan(64)
    scope {
        spawn worker(ch, state)
        spawn worker(ch, state)
        spawn worker(ch, state)
        spawn worker(ch, state)
        let _ = http.serve(srv, ch, 4, 50)
    }
    return Ok(0)
}
```

## 7. JSON Diagnostic Schema (`magic check <file.mg> --json`)
- Parse error: `{"ok":false,"stage":"parse","error":"..."}`
- Static check error: `{"ok":false,"stage":"check","diagnostics":[{"code":"...","line":12,"fn":"foo","message":"...","hint":"..."}]}` (`hint` is a self-healing fix suggestion string or `null`; human CLI prints `  hint: ...` under the diagnostic).
- Verification result: `{"ok":true|false,"total_ms":1.2,"proofs":[{"fn":"foo","passed":true,"cached":false,"obligations":5,"ms":12.3,"reason":null,"counterexample":{}}],"warnings":[{"code":"unused_need","line":1,"fn":"foo","message":"...","hint":"..."}]}`
Some diagnostics include a `hint` with a suggested change. A missing capability in a test points to the test's `with` clause. An unconsumed linear value defined in another module can be moved into an exported consuming function from that module or returned. Checker diagnostics show source names for imported types.
- Key diagnostic codes:
  `invalid_try`, `invalid_old`, `invalid_void_ok`, `duplicate_symbol`, `duplicate_trait`, `unknown_trait`, `missing_trait_method`, `trait_signature_mismatch`, `trait_bound_unsatisfied`, `linear_not_consumed`, `linear_param_needs_move`, `linear_branch_mismatch`, `linear_in_collection`, `linear_in_table`, `linear_in_mutex`, `mutex_reentrant_lock`, `suspend_in_lock`, `view_loop_only`, `view_escape`, `view_temporary`, `readonly_mutation`, `cannot_mutate_viewed`, `invalid_value_layout`, `invalid_array_length`, `unused_need`, `private_linear_consume`, `private_function`, `missing_else`, `missing_move`, `moved_borrow`, `use_after_move`, `cannot_mutate_borrow`, `mut_alias`, `arena_required`, `arena_escape`, `missing_capability`, `sandbox_capability_denied`, `wasm_capability_denied`, `fuel_exhausted`, `arena_oom`, `spawn_outside_scope`, `parallel_requires_pure`, `non_exhaustive_match`, `type_mismatch`, `type_inference`, `literal_out_of_range`, `invalid_control_flow`, `arity_mismatch`, `unbound_name`, `unknown_field`, `missing_field`, `unknown_struct`, `unknown_variant`, `unknown_method`, `unknown_provider`, `missing_return`.
"##;
