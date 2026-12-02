# Security policy

Report vulnerabilities privately through
[GitHub Security Advisories](https://github.com/magic-language/magic/security/advisories/new).
Include a minimal reproducer, the command and flags used, the output of
`magic --version`, your operating system and architecture, and the expected
and observed behavior. Include Clang, Z3 and Wasmtime versions when relevant.

## Isolation

Magic checks capability declarations, linear resource consumption, region
lifetimes, bounds and arithmetic. Z3 verifies contracts where you specify
them. Use process-level isolation and resource limits to compile or run
untrusted programs, including calls to Clang and Z3.

- Native builds execute with the host process's operating-system permissions.
- The Wasmtime host requires explicit per-invocation grants for guest I/O.
  It bounds guest memory, execution time and captured output.
- `magic isolate` enforces an explicit capability allowlist, instruction fuel
  and tracked allocations within the VM. Process memory also includes the
  interpreter and compiler.

See the [Wasm host guide](docs/wasm-host.md) for the import allowlist and
runtime limits.
