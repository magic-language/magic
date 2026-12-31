# Chapter 5: Linear Types

Think of a movie ticket or a bank escrow hold. You cannot lose it in the couch cushions, and you cannot hand the same ticket to two different ushers.

Most languages check rules like that at runtime  -  after a customer has already been double-charged or a database transaction has leaked open. Magic lets you write that rule directly into the type system using `linear struct`.

## The One Rule of Linear Values

A `linear struct` must be **consumed exactly once along every single code path**.

- Forget to consume it on an early `return` or `else` branch? **Compile error.**
- Try to consume it twice? **Compile error.**
- Try to silently drop it at the end of a function? **Compile error.**

Zero runtime flags. Zero overhead. The compiler tracks every branch for you.

## Three Keywords: `linear struct`, `move`, and `consume`

To make a protocol impossible to bypass, put the `linear struct` inside a `module`:

1. **`linear struct Hold`** marks the value as must-use-exactly-once.
2. **`move`** hands ownership from caller to callee. Both the parameter (`move h: Hold`) and the call site (`settle(move h)`) write `move` explicitly.
3. **`consume(move h)`** destroys the linear value  -  and **only functions inside the defining `module` are allowed to call `consume`**.

That last rule is the secret sauce. Outside callers can hold a `Hold`, pass it around, and read its fields, but they **cannot** throw it away themselves. They are forced to hand it back to `settle` or `refund`.

## Building a Leak-Proof Escrow `Hold`

```magic
module escrow {
    linear struct Hold {
        order_id: i64
        cents: i64
    }

    fn open_hold(order_id: i64, cents: i64) -> Hold {
        return Hold(order_id: order_id, cents: cents)
    }

    fn settle(move h: Hold) -> i64 {
        let payout = h.cents
        consume(move h)
        return payout
    }

    fn refund(move h: Hold) -> i64 {
        consume(move h)
        return 0
    }
}

fn finish_checkout(order_id: i64, cents: i64, card_ok: bool) -> i64 {
    let h = open_hold(order_id, cents)
    if card_ok {
        return settle(move h)
    }
    return refund(move h)
}

test "escrow settles or refunds on every path" {
    assert finish_checkout(1, 2500, true) == 2500
    assert finish_checkout(2, 2500, false) == 0
}
```

Trace `finish_checkout`:
- When `card_ok` is `true`, `h` moves into `settle` and gets consumed.
- When `card_ok` is `false`, `h` moves into `refund` and gets consumed.

Every path consumes `h` once. The compiler signs off.

## Catching a Leaked Hold at Compile Time

Now look what happens if a tired engineer forgets to refund `h` on the error path:

```magic-fail
module escrow {
    linear struct Hold {
        cents: i64
    }

    fn open_hold(cents: i64) -> Hold {
        return Hold(cents: cents)
    }

    fn settle(move h: Hold) -> i64 {
        let payout = h.cents
        consume(move h)
        return payout
    }
}

fn buggy_checkout(cents: i64, card_ok: bool) -> i64 {
    let h = open_hold(cents)
    if card_ok {
        return settle(move h)
    }
    return 0
}
```

`magic check` refuses to compile `buggy_checkout`: `h` is still live when `return 0` runs.

## Catching a Double-Spend at Compile Time

What if someone tries to settle the same `Hold` twice?

```magic-fail
module escrow {
    linear struct Hold {
        cents: i64
    }

    fn open_hold(cents: i64) -> Hold {
        return Hold(cents: cents)
    }

    fn settle(move h: Hold) -> i64 {
        let payout = h.cents
        consume(move h)
        return payout
    }
}

fn double_spend(cents: i64) -> i64 {
    let h = open_hold(cents)
    let first = settle(move h)
    let second = settle(move h)
    return first + second
}
```

Again, `magic check` rejects the second `move h` because `h` was already consumed on the previous line.

## Where Linear Types Shine

Use `linear struct` whenever forgetting a step or repeating a step costs money or corrupts state:
- Payment holds (`settle` or `refund`)
- Database transactions that must be committed or rolled back
- Network connections and file locks (`close` or `release`)

## Scoped destruction

`scoped let resource = acquire()?` registers the type's `drop` once
acquisition succeeds. The checker prevents moving the scoped binding out
of its scope. Destructors run in reverse declaration order on ordinary
scope exits, including early returns through `?`. A destructor can declare
capabilities, which the enclosing function must also provide.

The [linear resources example](../../examples/linear_resources.mg) wraps
a real listening socket and checks the handle is retired both after
success and after a failed setup.

Next: [Chapter 6: Capabilities & Sandboxing](ch06-capabilities-and-sandboxing.md).
