# The Magic Book

Learn Magic from your first program through native builds, WebAssembly, and Z3 contracts.

## Chapters

| # | Chapter | What You Learn | Time |
| --- | --- | --- | --- |
| 1 | [Getting Started](ch01-getting-started.md) | Install Magic, scaffold a project, run VM, native and Wasm builds, and learn how blocks and statements are written | 3 min |
| 2 | [Basics & Control Flow](ch02-basics-and-control-flow.md) | `let` vs `let mut`, explicit casts, `if` & `match` expressions, safe `0..n` / `0..=n` ranges, `+=`, and pipe `\|>` | 4 min |
| 3 | [Structs, Enums & Errors](ch03-structs-enums-and-errors.md) | Structs, `impl` methods, payload enums, `Option<T>`, `Result<T, E>`, `?`, `Ok()`, and LIFO `defer` cleanup | 4 min |
| 4 | [Memory Without GC or Lifetimes](ch04-memory-without-gc-or-lifetimes.md) | Arenas, generational pools, reference counting, borrowed views and inline records | 5 min |
| 5 | [Linear Types](ch05-linear-types.md) | Values the compiler refuses to drop or spend twice (`linear struct`, `move`, `consume`) with an escrow `Hold` and scoped listener cleanup | 4 min |
| 6 | [Capabilities & Sandboxing](ch06-capabilities-and-sandboxing.md) | Pure-by-default functions, `needs { io, fs, net, clock, async, par }`, `magic isolate`, and Wasm capability locks | 4 min |
| 7 | [Traits & Generics](ch07-traits-and-generics.md) | `trait`, `impl Trait for Type`, `<T: Trait>` bounds, monomorphization, static effect handlers and `priv fn` | 4 min |
| 8 | [Formal Verification with Z3](ch08-formal-verification-with-z3.md) | Proving `requires`, `ensures` and loop invariants, plus counterexamples and `magic inspect` | 5 min |
| 9 | [Fuzzing & Crash Simulation](ch09-fuzzing-and-crash-simulation.md) | Property `fuzz` blocks with shrinking, wrapping bitwise math, and `magic sim` multi-actor crash simulation | 4 min |
| 10 | [Building Real Apps](ch10-building-real-apps.md) | `magic.toml` & `magic add`, HTTP/1.1 + RFC-8259 JSON APIs, binary `fs_pread`/`fs_pwrite`, and native builds | 5 min |

## How to Read This Book

- **Code fences marked `magic`** show Magic source. Some blocks are excerpts from larger programs.
- **Code fences marked `magic-fail`** are broken on purpose so you can see the exact compiler error or Z3 counterexample.

Start with [Chapter 1: Getting Started](ch01-getting-started.md).
