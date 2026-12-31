# Chapter 1: Getting Started

Magic is a statically typed systems and scripting language with one job: let you write code fast, catch bugs before they ship, and compile that same `.mg` file to a fast VM, a native binary, or a tiny WebAssembly module.

## Install Magic

Follow the [quickstart](../../README.md#quickstart) to build or install Magic and put it on your `PATH`.

The starter created by `magic init` includes a contract, so it needs Z3. You can run the greeting program below and build it for WebAssembly with Magic alone. Install Clang and a linker with LTO support for `magic build --release`. [Chapter 8](ch08-formal-verification-with-z3.md) explains how to write and check contracts.

## Your First Project

Create a starter project with `magic init`:

```sh
magic init hello
cd hello
```

That gives you three files: `magic.toml` (project manifest), `main.mg` (source + tests), and `README.md`.

Here is a complete Magic program with a unit test right below `main`:

```magic
fn greet(name: str) -> str {
    let clean = name |> trim() |> to_upper()
    return f"Hello, {clean}!"
}

fn main() needs { io } {
    print(greet("  magic  "))
}

test "greet trims and uppercases" {
    assert greet("  ada ") == "Hello, ADA!"
}
```

Save that as `main.mg` and run the four commands you will use every day:

```sh
magic check main.mg
magic test main.mg
magic run main.mg
magic fmt main.mg
```

- `magic check` verifies types, capabilities, arenas, linear values, and any Z3 contracts.
- `magic test` runs every `test` and `fuzz` block on the deterministic VM.
- `magic run` executes `main()` on the VM with near-zero startup lag.
- `magic fmt` formats the file to canonical 4-space indentation.

## One File, Two Compiled Targets

When you are ready to ship, compile the exact same file to native machine code or WebAssembly:

```sh
magic build --release main.mg -o hello
./hello

magic build --wasm main.mg -o hello.wasm
```

- `--release` lowers Magic to C11 and compiles with Clang `-O3` and LTO into a standalone native binary. Use `--dev` during debugging for faster compiles and full runtime checks.
- `--wasm` emits a WebAssembly 1.0 binary directly from the Magic compiler with zero external toolchain. Pure modules ship with zero imports.

## Blocks and statements

Braces delimit blocks, and newlines or semicolons separate statements. Line and
block comments are supported. Function names, `needs` clauses and contracts
make the example's intent visible to both the reader and the compiler.

Try the [sandboxed plugin](../../examples/sandboxed_plugin.mg) next. It has a
pure policy, a deterministic test and an `io`-only command-line entry point.

Next: [Chapter 2: Basics & Control Flow](ch02-basics-and-control-flow.md).
