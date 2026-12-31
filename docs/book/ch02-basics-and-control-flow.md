# Chapter 2: Basics & Control Flow

Magic keeps variables boring on purpose. Values do not change behind your back, numbers never silently change width, and overflow traps instead of wrapping into nonsense.

## `let` vs `let mut`

Bindings are immutable by default. Add `mut` when you plan to reassign a variable or pass it for in-place updates:

```magic
fn bump(mut counter: i64, step: i64) {
    counter += step
}

test "let mut and compound assignment" {
    let base = 10
    let mut score = base
    score += 5
    score -= 2
    bump(mut score, 7)
    assert score == 20
}
```

Notice `bump(mut score, 7)`. Both the function signature and the call site say `mut`, so you can spot every mutation at a glance while reading a call.

## Types and Explicit Casts

Magic gives you 10 numeric types  -  `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`  -  plus `bool`, `str`, `bytes`, and `void`.

- Unconstrained integer literals default to `i64`; float literals default to `f64`.
- Typed literals adapt when the type is known (`let port: u16 = 8080`) and fail at compile time if out of range.
- There is **no implicit numeric coercion**. Convert explicitly with cast calls like `i64(x)` or `f64(total)`.
- Arithmetic (`+`, `-`, `*`, `/`, `%`) checks for overflow and division by zero.

```magic
fn average_score(total: i32, count: i64) -> f64 {
    let wide = i64(total)
    return f64(wide) / f64(count)
}

test "explicit casts and string interpolation" {
    let avg = average_score(15, 2)
    let label = f"avg={fmt_f64(avg, 1)}"
    assert label == "avg=7.5"
}
```

Plain `"..."` strings are strictly literal (so braces like `"{}"` or JSON need no escaping). Prefix a string with `f"..."` to interpolate `{expr}` values; inside `f"..."`, double literal braces as `{{` or `}}`.

## `if` and `match` Are Expressions

In Magic, `if` and `match` produce values, just like functions. An `if` expression requires an `else` branch so a value always comes out. A `match` expression checks that every case is covered at compile time:

```magic
fn grade_tier(score: i64) -> str {
    return if score >= 90 {
        "S"
    } else if score >= 75 {
        "A"
    } else if score >= 60 {
        "B"
    } else {
        "C"
    }
}

fn format_grade(res: Result<i64, str>) -> str {
    return match res {
        Ok(n) => "tier:" + grade_tier(n)
        Err(msg) => "err:" + msg
    }
}

test "if and match expressions" {
    assert grade_tier(92) == "S"
    assert grade_tier(64) == "B"
    assert format_grade(Ok(80)) == "tier:A"
    assert format_grade(Err("absent")) == "err:absent"
}
```

Use `=>` for single-expression match arms, and `{ ... }` or `=> { ... }` when an arm runs multiple statements.

## Safe Range Loops (`0..n` and `0..=n`)

Classic `for (int i = 0; i <= n; i++)` loops are famous for off-by-one bugs and integer wraparound at `INT_MAX`. Magic gives you two clear forms:

- `0..n` stops **before** `n` (exclusive).
- `0..=n` includes `n` and handles boundary values safely without overflowing the loop counter.

```magic
fn sum_range(n: i64) -> i64 {
    let mut total = 0
    for i in 1..=n {
        total += i
    }
    return total
}

fn count_evens(limit: i64) -> i64 {
    let mut hits = 0
    for i in 0..limit {
        if i % 2 == 0 {
            hits += 1
        }
    }
    return hits
}

test "exclusive and inclusive ranges" {
    assert sum_range(5) == 15
    assert count_evens(6) == 3
}
```

You also have `for item in xs`, `while cond`, `break`, and `continue`.

## The Pipe Operator (`|>`)

Nested calls read inside-out: `add_prefix(replace(to_lower(trim(raw)), " ", "-"))`. The pipe operator `|>` flips that into a left-to-right assembly line, feeding the left value into the first argument (or method receiver) of the next call:

```magic
fn tag_slug(slug: str) -> str {
    return "tag:" + slug
}

fn normalize_tag(raw: str) -> str {
    return raw |> trim() |> to_lower() |> replace(" ", "-") |> tag_slug()
}

test "pipe builds left-to-right pipelines" {
    assert normalize_tag("  Fast Safe Wasm  ") == "tag:fast-safe-wasm"
}
```

No temporary variables, no backward reading.

The [log analyzer](../../examples/log_analyzer_cli.mg) uses `while let` to read
records until EOF, `if` to select input and `match` to handle optional decoded views.

Next: [Chapter 3: Structs, Enums & Errors](ch03-structs-enums-and-errors.md).
