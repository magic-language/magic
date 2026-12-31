# Magic v0.1.0 Documentation

- [Runnable examples](../README.md#run-the-examples) cover services, verification, storage and tooling.
- [Quickstart](../README.md#quickstart) to build Magic and run your first program.
- [The Magic Book](book/README.md) for a chapter-by-chapter introduction.
- [Language Tour](tour.md) for syntax and examples.
- [Standard Library Reference](stdlib.md) for core collections, I/O, HTTP, concurrency and cancellation.
- [Verification and Sandboxing](verification.md) for Z3 proofs, fuzz tests, simulation and isolation.
- [AST-Aware Git Merge Driver](vcs.md) for merging independent edits to Magic declarations.
- [Wasm Host ABI](wasm-host.md) for embedding Magic modules with capability checks and resource limits.
- [Language Specification](../spec.md) for detailed semantics.

## CLI Cheat Sheet

| Command | Purpose |
| --- | --- |
| `magic init <dir>` | Scaffold a new project with `main.mg` and tests |
| `magic init-git` | Configure `.gitattributes` and Git AST merge driver for `.mg` files |
| `magic merge-driver <base> <ours> <theirs>` | AST-aware commutative 3-way Git merge driver for `.mg` files |
| `magic check <file.mg> [--json] [--no-cache]` | Type, ownership, capability, region, and Z3 proof check |
| `magic fmt [--check] <file.mg>` | Canonical 4-space formatter |
| `magic test <file.mg> [--seed N] [--fuzz-runs N]` | Run `test` and `fuzz` blocks with deterministic providers |
| `magic run <file.mg> [-- args...]` | Run `main()` on the VM |
| `magic build --release <file.mg> -o <out>` | Compile to optimized native binary via Clang C11 + LTO |
| `magic build --dev <file.mg> -o <out>` | Fast unoptimized native build with full runtime checks |
| `magic build --release --lib <file.mg>` | Compile & verify a library module without `main()` |
| `magic build --wasm [--fuel N] [--mem-pages P] <file.mg> -o <out.wasm>` | Direct zero-dependency WebAssembly 1.0 binary |
| `magic isolate <file.mg> [--fuel N] [--mem-kb K] [--allow caps]` | Run on VM with capability, memory, and instruction caps |
| `magic sim <file.mg> [--seed N] [--runs N]` | Deterministic concurrent schedule fuzzer |
| `magic inspect <file.mg>` | Audit signatures, capabilities, contracts, and proof status |
| `magic lsp` | Built-in zero-dependency Language Server Protocol server |
| `magic skill [--full]` | Print the compact or expanded language reference |

## Contributing to Docs

Keep examples concise and verify runnable examples with `magic check` and `magic test`.
