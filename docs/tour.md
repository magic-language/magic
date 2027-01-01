# 10-Minute Tour of Magic

Magic programs use braces `{ ... }` for blocks, separate statements with newlines (optional `;` separators are also accepted and stripped by `magic fmt`), and support `//` line comments and nested `/* ... */` block comments.

## 1. Values, Types, Tuples, Slicing, and Explicit Casts

Magic has 10 numeric types (`i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`), plus `bool`, `str`, `bytes`, `void`, and 2+ element tuples `(T, U, ...)`.

- Tuple values `(lo, hi)` support positional field indexing (`p.0`, `p.1`, `p.0.1`), structural equality, formatting, and `let` destructuring (`let (lo, hi) = bounds(xs)`, `let (mut a, _) = pair`).
- Range slicing shorthand works on both strings (`s[a..b]`, `s[a..]`, `s[..b]`, clamped UTF-8 like `s.slice(a, b)`) and lists (`xs[a..b]`, `xs[a..]`, `xs[..b]`, returns a new `[T]` copy and traps on out-of-bounds `a < 0`, `a > len`, `b < a`, or `b > len`).
- Plain `"..."` strings are strictly literal (braces `{` and `}` are verbatim, so `"{}"` and `"{\"ok\":true}"` need no brace escaping); prefix with `f"..."` for `{expr}` interpolation (escaping literal braces as `{{`/`}}`). Raw string literals `r"..."` and `r#"..."#` (or `r##"..."##`) disable backslash escaping as well, making JSON payloads and paths clean without escaping (`r#"{"ok":true,"x":"a{b}"}"#`).
- Pure built-in `json_encode(val) -> str`, `json_decode<T>(s: str) -> Result<T, str>`, and `json_parse_str(raw: str) -> Result<str, str>` (also accessible via `import std/json as json` as `json.encode(val)` / `json.decode<T>(s)`) serialize and deserialize nested structs (with `@json("wire", default: expr)` field renames and missing-field defaults), unit enums (`@json(lowercase|UPPERCASE|snake_case)` or exact variant names), lists, `Option<T>`, `Map<str, V>`, and scalars across VM, Native, and Wasm with path-aware decode errors and zero macros or dependencies.
- Universal collection, string, map, and set methods work across VM, Native, and Wasm: `xs.is_empty()`, `xs.pop()`, `xs.extend(other)`, `xs.copy()`, `xs.contains(v)`, `xs.join(sep)`, `s.is_empty()`, `s.as_bytes()`, `s.parse_f64()`, `m.is_empty()`, `m.insert(k, v)`, `m.contains_key(k)`, `m.values()`, `m.copy()`, and first-class `Set<T>` (`Set.new()`, `.insert(v) -> bool`, `.contains(v)`, `.remove(v) -> bool`, `.items()`, `.copy()`, `for x in set`, `==`).
- Pure binary bit/endian helpers (`to_le_bytes()` on `u32`/`u64`/`i32`/`i64`/`f32`/`f64`, `f32.to_bits()`/`f64.to_bits()`, and `f32_from_bits`/`f64_from_bits`) emit exact IEEE-754 and little-endian byte representations with zero capabilities across VM, Native, and Wasm.

```magic
fn bounds(xs: [i64]) -> (i64, i64) {
    let mut lo = xs[0]
    let mut hi = xs[0]
    for x in xs[1..] {
        lo = min(lo, x)
        hi = max(hi, x)
    }
    return (lo, hi)
}

test "tuples and slicing" {
    let (lo, hi) = bounds([5, 1, 9, 3])
    assert lo == 1 and hi == 9
    assert "magic-lang"[..5] == "magic"
}
```

- Integer literals adopt the expected type from context (`let b: u8 = 200`) and fail at compile time if out of range. Unconstrained integer literals default to `i64`; unconstrained float literals default to `f64`.
- There is **no implicit numeric coercion**. Convert explicitly with cast calls like `u64(x)`, `i32(n)`, or `f64(total)`.
- Arithmetic (`+`, `-`, `*`, `/`, `%`) and bit shifts (`<<`, `>>`) are checked and trap on overflow, division by zero, or invalid shift counts. For intentional 2's-complement wraparound on `i32`/`i64`/`u32`/`u64`, use `wrapping_add`, `wrapping_sub`, and `wrapping_mul`.

```magic
fn normalize(raw: i32, bias: i64) -> i64 {
    let wide = i64(raw)
    return wide + bias
}
```

Variables are immutable by default. Add `mut` to mutate a binding or a parameter in place:

```magic
fn bump(mut x: i64) {
    x += 1
}

test "mut binding and param" {
    let mut n = 41
    bump(mut n)
    assert n == 42
}
```

Nested field and index targets can also be mutated in place whenever the root binding is `mut`:

```magic
struct Bucket {
    count: i64
    items: [i64]
}

struct Store {
    buckets: [Bucket]
}

test "nested in-place mutation" {
    let mut s = Store(buckets: [Bucket(count: 1, items: [10, 20])])
    s.buckets[0].count += 4
    s.buckets[0].items[1] = 99
    assert s.buckets[0].count == 5
    assert s.buckets[0].items[1] == 99
}
```

## 2. Control Flow: `if` Expressions, Ranges, and `match`

`if` and `match` both work as statements and as value expressions. An `if` expression requires an `else` branch, and a `match` expression must be exhaustive with matching arm types (or diverging `return`/`break`/`continue`):

```magic
fn label(score: i64) -> str {
    return if score >= 90 {
        "A"
    } else if score >= 70 {
        "B"
    } else {
        "C"
    }
}

fn format_status(res: Result<i64, str>) -> str {
    let label = match res {
        Ok(n) => {
            let doubled = n * 2
            f"ok:{doubled}"
        }
        Err(e) => f"err:{e}"
    }
    return label
}
```

Range loops support exclusive `a..b` and overflow-safe inclusive `a..=b`, alongside `for item in xs`, `for x in xs.view(start, end)` (zero-copy, zero-allocation subrange loop that rejects mutating `xs` inside the body), `for x in set`, `for item in table`, `while cond`, `while let pat = expr`, `break`, and `continue`:

```magic
fn drain_sum(mut work: [i64]) -> i64 {
    let mut total = 0
    while let Some(v) = work.pop() {
        total += v
    }
    return total
}

fn sum_inclusive(n: i64) -> i64 {
    let mut total = 0
    for i in 1..=n {
        total += i
    }
    return total
}
```

## 3. Pipes (`|>`)

The left-associative pipe operator `|>` passes the left-hand value as the first argument to a free function or receiver of a method:

```magic
fn double(x: i64) -> i64 {
    return x * 2
}

fn add(x: i64, y: i64) -> i64 {
    return x + y
}

test "pipes" {
    let n = 5 |> double() |> add(3)
    assert n == 13
    let clean = "  Hello World  " |> trim() |> to_lower()
    assert clean == "hello world"
}
```

## 4. Structs, Enums, Generics, Traits, and `impl`

Structs are constructed with named fields `Point(x: 1, y: 2)`. Enums support typed payloads and exhaustive `match`. Structs and functions support monomorphized generics `<T>` with zero boxing, and traits (`trait`, `impl Trait for Type`, `<T: Trait>` or `<T: A + B>`) compile to static zero-overhead monomorphized dispatch with no vtables.

```magic
struct Boxed<T> {
    val: T
}

struct Rect {
    w: i64
    h: i64
}

trait Measurable {
    fn size(self) -> i64
}

impl Measurable for Rect {
    fn size(self) -> i64 {
        return self.w * self.h
    }
}

fn double_size<T: Measurable>(x: T) -> i64 {
    return x.size() * 2
}

enum Cmd {
    Set(str, i64)
    Reset
}

impl<T> Boxed<T> {
    fn get(self) -> T {
        return self.val
    }
}

fn describe(c: Cmd) -> str {
    return match c { Set(k, v) => f"{k}={v}", Reset => "reset" }
}
```

Declarations are public by default (no `pub` keyword). Use `priv fn` to keep helper functions private to their defining file or `module` block  -  they never collide across imports and are excluded from Wasm exports.

For multi-file projects, use `import lib/math` (flat) or qualified imports `import lib/alpha as a` / `import lib/beta as b` so two modules can define the same public struct, enum, or function names without colliding (`a.Item`, `a.make(5)`, `a.Tag::Score(7)`, `b.make(5)`). The embedded standard library provides `std/fs`, `std/http`, `std/json`, `std/log`, `std/crypto`, `std/env`, `std/time`, `std/proc`, `std/url`, `std/router`, `std/ws`, `std/uuid` and `std/datetime`. The compiler resolves these imports without external files, including in the browser. The [web and timestamp modules](stdlib.md#web-and-timestamp-modules) use their module name as the default namespace. In a directory with `magic.toml`, run `magic check`, `magic test [--list | -k substr]`, and `magic build --release` with no file path argument.

## 5. `Result`, `Option`, `Ok()`, and `?`

Use `Result<T, E>` (`Ok(v)`, `Err(e)`) and `Option<T>` (`Some(v)`, `None`) for recoverable errors and absent values. For empty success payloads (`Result<void, E>`), write `Ok()`:

```magic
fn check_positive(n: i64) -> Result<void, str> {
    if n <= 0 {
        return Err("must be positive")
    }
    return Ok()
}

fn run_checks(a: i64, b: i64) -> Result<i64, str> {
    check_positive(a)?
    check_positive(b)?
    return Ok(a + b)
}

test "try works directly in test blocks" {
    check_positive(3)?
    let total = run_checks(2, 5)?
    assert total == 7
}
```

Postfix `?` also works directly inside `test` blocks: if a `Result` is `Err(e)` or an `Option` is `None`, the test fails cleanly with the error value.

## 6. Deterministic Cleanup with `defer`

`defer <stmt>` or `defer { ... }` schedules cleanup statements to run in **LIFO** (reverse) order whenever the enclosing block exits  -  whether via normal fallthrough, `return`, `?` early return, `break`, or `continue`.

```magic
fn save_atomic(path: str, data: str) -> Result<void, str> needs { fs } {
    let tmp = f"{path}.tmp"
    defer fs_remove(tmp)
    fs_write_text_sync(tmp, data)?
    fs_rename(tmp, path)?
    return Ok()
}
```

## 7. Linear Types and Arenas

A `linear struct` must be consumed **exactly once** on every control-flow path via `move` or `consume(move x)`. Only the defining `module` may call `consume(move x)`, giving compile-time protocol safety without runtime overhead:

```magic
module lock {
    linear struct Guard {
        id: i64
    }

    fn acquire(id: i64) -> Guard {
        return Guard(id: id)
    }

    fn release(move g: Guard) -> i64 {
        let id = g.id
        consume(move g)
        return id
    }
}
```

For fast scoped scratch memory, allocate inside `arena { ... }`. The region checker rejects any escape of arena-backed slices outside the `arena` block. For persistent ASTs, IRs, and graphs, store nodes in `Table<T>` and link them with 4-byte typed `Idx<T>` handles (`enum Expr { Int(i64), Add(Idx<Expr>, Idx<Expr>) }`) with direct `t[idx]` access and zero GC overhead:

```magic
fn scratch_sum(n: i64) -> i64 {
    arena {
        let mut xs = arena.slice(n, 1)
        let mut s = 0
        for i in 0..xs.len() {
            s += xs[i]
        }
        return s
    }
}
```

## 8. Explicit Capabilities (`needs { ... }`)

Functions are pure by default. Side effects require explicit capability declarations (`needs` is contextual, so it can still be used as a field, variable, or function name):

- `io`  -  `print`, `eprint`, `args`, `read_stdin`, `exit`
- `env`  -  `env_get` (forbidden in Wasm)
- `fs`  -  file reading, writing, binary `fs_read_bytes`/`fs_write_bytes`, random-access `pread`/`pwrite`, sync, rename, exists, remove (forbidden in Wasm)
- `clock`  -  `now_ms`, `clock_us`, `advance_clock`
- `net`  -  TCP/HTTP host operations including `http_respond_bytes` (forbidden in Wasm)
- `rand`  -  OS CSPRNG (`rand_bytes`, `rand_u64`; forbidden in Wasm)
- `exec`  -  direct subprocess execution (`exec_run`; forbidden in Wasm)
- `ffi`  -  `extern "C" fn` native C FFI calls with `[link]` in `magic.toml` or `--link <lib>` (forbidden in Wasm)
- `async`  -  `scope { spawn ... }` and `chan<T>`
- `par`  -  `parallel_map`, `parallel_sum`

For shared mutable state across tasks, wrap values in `Mutex<T>` (`Mutex.new(val)`) and access them inside a scoped `lock mu as [mut] s { ... }` block or expression. `magic check` rejects reentrant locks on the same target (`[mutex_reentrant_lock]`), linear payloads (`[linear_in_mutex]`), and direct or transitive suspending operations (network I/O, channels, `sleep_ms`, subprocess waits, `scope`/`spawn`, or `extern "C"` FFI) while a lock is held (`[suspend_in_lock]`): perform blocking work before entering `lock`, then update locked state briefly.

## 9. Verification, Fuzzing, and Simulation

Start a function body with `requires` / `ensures` and a `while` loop with `invariant` to discharge integer safety and correctness proofs via Z3 during `magic check`. Add property tests with `fuzz` and run deterministic concurrency checks with `magic sim`:

```magic
fn clamp_nonneg(x: i64) -> i64 {
    ensures result >= 0
    return if x < 0 { 0 } else { x }
}

fuzz "clamp never negative"(x: i64 in -1000..1000) {
    assert clamp_nonneg(x) >= 0
}
```

See the [Verification & Sandboxing Guide](verification.md) for full details.

The [example index](../README.md#run-the-examples) includes a
[log analyzer](../examples/log_analyzer_cli.mg) for views and inline value
types, a [linear listener](../examples/linear_resources.mg) for scoped
destruction and an [effect handler](../examples/effect_handlers.mg) for
compile-time selection of a provider.
