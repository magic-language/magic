# Chapter 7: Traits & Generics

Copy-pasting the same helper for `Rect`, `Circle`, and `Square` gets old fast. Magic gives you generics (`<T>`) and traits (`trait`, `impl Trait for Type`)  -  and compiles them with zero runtime tax.

## Generics Without Boxing

Put `<T>` on a struct, `impl` block, or function to write reusable code that works across any type:

```magic
struct Boxed<T> {
    value: T
}

impl<T> Boxed<T> {
    fn get(self) -> T {
        return self.value
    }
}

fn pick_first<T>(use_a: bool, a: T, b: T) -> T {
    return if use_a { a } else { b }
}

test "generic structs and functions" {
    let b = Boxed(value: 42)
    assert b.get() == 42
    assert pick_first(true, "cat", "dog") == "cat"
    assert pick_first(false, 10, 20) == 20
}
```

## Traits: Shared Behavior by Contract

A `trait` lists the methods a type must provide. You then implement that trait for each concrete type using `impl Trait for Type`, and constrain generic functions with `<T: Trait>` (or multiple bounds like `<T: Area + Named>`):

```magic
struct Rect {
    w: i64
    h: i64
}

struct Square {
    side: i64
}

trait Area {
    fn area(self) -> i64
}

trait Label {
    fn label(self) -> str
}

impl Area for Rect {
    fn area(self) -> i64 {
        return self.w * self.h
    }
}

impl Label for Rect {
    fn label(self) -> str {
        return "rect"
    }
}

impl Area for Square {
    fn area(self) -> i64 {
        return self.side * self.side
    }
}

impl Label for Square {
    fn label(self) -> str {
        return "square"
    }
}

fn describe_double<T: Area + Label>(shape: T) -> str {
    let doubled = shape.area() * 2
    return f"{shape.label()}:{doubled}"
}

test "trait bounds dispatch statically" {
    let r = Rect(w: 4, h: 7)
    let s = Square(side: 6)
    assert describe_double(r) == "rect:56"
    assert describe_double(s) == "square:72"
}
```

If a trait method declares `needs { io }` or `mut self`, every `impl` for that trait must match the exact signature and capabilities.

## Zero-Cost Monomorphization (No Hidden Vtables)

In Java or Go interfaces, calling a method on an interface jumps through a runtime dispatch table (a vtable) and often heap-allocates the value behind a pointer.

Magic uses **static monomorphization** instead. Think of a generic function like a stencil: when your program calls `describe_double(r)` and `describe_double(s)`, the compiler stamps out two plain concrete functions  -  one specialized for `Rect` and one specialized for `Square`.

- **Zero vtables.** Every call is a direct static call.
- **Zero heap boxing.** Structs stay flat in registers or on the stack.
- **Full inlining.** Clang `-O3` can inline `shape.area()` straight into the caller, turning `describe_double(Rect(w: 4, h: 7))` into plain integer math.

## Keeping Helpers Private with `priv fn`

By default, top-level functions are visible to importers and exported in WebAssembly builds. Prefix internal helpers with `priv fn` to hide them inside their defining file or `module`:

```magic
priv fn clamp_min(x: i64, lo: i64) -> i64 {
    return if x < lo { lo } else { x }
}

fn safe_discount(price: i64, off: i64) -> i64 {
    return clamp_min(price - off, 0)
}

test "priv helper stays internal" {
    assert safe_discount(100, 30) == 70
    assert safe_discount(20, 50) == 0
}
```

Two practical wins from `priv fn`:
1. Helper names like `clamp_min` or `parse_digit` never collide when you import another module.
2. `magic build --wasm` excludes `priv fn` from exports, keeping your `.wasm` surface clean and small.

## Static effect implementations

Traits describe methods on values. An `effect` declares operations that
callers can list by name in `needs { ... }`. Implement the effect for a
provider type and install a provider with `handle Effect with provider { ... }`.
Calls in the block resolve to that implementation, including through helper
functions. The compiler specializes the calls without a runtime handler lookup.
A provider's real capabilities, such as `clock`, still need to be available at
the handler site.

The [effect handlers example](../../examples/effect_handlers.mg) runs one
lease-expiry check with the system clock and a deterministic test clock.

Next: [Chapter 8: Formal Verification with Z3](ch08-formal-verification-with-z3.md).
