# Chapter 3: Structs, Enums & Errors

Real programs model domain data and handle failures without crashing. Magic uses structs, payload enums, `Option<T>`, `Result<T, E>`, `?`, and `defer`  -  no `null` pointers and no hidden exceptions.

## Structs and `impl` Methods

Structs group named fields. You always construct them with field names (`Account(owner: "ada", cents: 500)`) so you can never accidentally swap two `i64` arguments. Attach behavior with `impl`:

```magic
struct Account {
    owner: str
    cents: i64
}

impl Account {
    fn summary(self) -> str {
        return f"{self.owner}:{self.cents}"
    }

    fn deposit(mut self, amount: i64) {
        self.cents += amount
    }
}

test "struct methods and in-place mutation" {
    let mut acc = Account(owner: "ada", cents: 500)
    acc.deposit(250)
    assert acc.summary() == "ada:750"
}
```

Methods taking `self` read fields; methods taking `mut self` update the struct in place.

## Payload Enums

An enum lists the exact shapes a value can take, and each variant can carry typed data. Think of an enum as a sealed envelope: you cannot read what is inside until you open it with `match`, and the compiler insists you handle every variant.

```magic
enum Action {
    Deposit(i64)
    Withdraw(i64)
    Freeze
}

fn describe_action(a: Action) -> str {
    return match a {
        Deposit(n) => f"+{n}"
        Withdraw(n) => f"-{n}"
        Freeze => "frozen"
    }
}

test "exhaustive payload enum match" {
    assert describe_action(Deposit(100)) == "+100"
    assert describe_action(Withdraw(40)) == "-40"
    assert describe_action(Freeze) == "frozen"
}
```

## `Option<T>`, `Result<T, E>`, `?`, and `Ok()`

Magic has no `null` and no `try/catch`. Instead, the standard library gives you two built-in enums:

- `Option<T>` is `Some(v)` or `None`  -  use it when a value may legitimately be absent (like a map lookup or parsing an integer).
- `Result<T, E>` is `Ok(v)` or `Err(e)`  -  use it when an operation can fail with a reason. When there is no return value on success (`Result<void, E>`), write `Ok()`.

Postfix `?` unwraps `Ok(v)` (or `Some(v)`) and immediately returns `Err(e)` (or `None`) from the current function. It also works directly inside `test` blocks:

```magic
fn check_positive(n: i64) -> Result<void, str> {
    if n <= 0 {
        return Err("must be positive")
    }
    return Ok()
}

fn parse_positive_pair(a: str, b: str) -> Result<i64, str> {
    let x = match a.trim().parse_i64() {
        Some(v) => v
        None => return Err("bad first number")
    }
    let y = match b.trim().parse_i64() {
        Some(v) => v
        None => return Err("bad second number")
    }
    check_positive(x)?
    check_positive(y)?
    return Ok(x + y)
}

test "result propagation and test try" {
    let sum = parse_positive_pair(" 12 ", "30")?
    assert sum == 42
    assert parse_positive_pair("-1", "5") == Err("must be positive")
    assert parse_positive_pair("abc", "5") == Err("bad first number")
}
```

## Deterministic Cleanup with `defer`

When a function acquires a temporary file, lock, or trace step, you want cleanup to happen no matter how the function exits  -  normal return, early `return`, or `?` failure.

`defer` puts a statement on a stack and runs all deferred statements in **LIFO** (last-in, first-out) order when the enclosing block finishes:

```magic
fn run_steps(mut log: StrBuf, fail_early: bool) -> Result<void, str> {
    log.push("open")
    defer log.push(">close_db")
    defer log.push(">close_tx")
    if fail_early {
        log.push(">abort")
        return Err("disk full")
    }
    log.push(">commit")
    return Ok()
}

test "defer runs in LIFO order on ok and err" {
    let mut ok_log = StrBuf.new(64)
    run_steps(mut ok_log, false)?
    assert ok_log.to_str() == "open>commit>close_tx>close_db"

    let mut err_log = StrBuf.new(64)
    let res = run_steps(mut err_log, true)
    assert res == Err("disk full")
    assert err_log.to_str() == "open>abort>close_tx>close_db"
}
```

Notice `close_tx` runs before `close_db` on both paths. Cleanup sits right next to acquisition, so you never forget to unwind an inner resource.

The [verified ledger](../../examples/verified_ledger.mg) groups balances into a
record and returns a `Result` from its public transfer function. The
[linear listener](../../examples/linear_resources.mg) shows cleanup when a
`?` returns an error before the enclosing function reaches its final statement.

Next: [Chapter 4: Memory Without GC or Lifetimes](ch04-memory-without-gc-or-lifetimes.md).
