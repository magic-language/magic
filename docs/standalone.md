# Running a release archive

Extract the archive for your platform. It includes the compiler, an adjacent Z3
binary, the examples, documentation and licenses. Run these commands from the
extracted `magic` directory.

```sh
./magic --version
./magic run examples/sandboxed_plugin.mg
./magic test examples/sandboxed_plugin.mg
./magic check --no-cache examples/verified_ledger.mg
```

The ledger verifies conservation and non-negative balances. The compiler can use
its adjacent Z3 binary or a Z3 installation on `PATH`.

```sh
printf 'INFO ready\nERROR upstream timeout\n' | ./magic run examples/log_analyzer_cli.mg -- --stdin
./magic run examples/http_service.mg
./magic isolate examples/sandboxed_plugin.mg --allow io --json
./magic build --wasm examples/sandboxed_plugin.mg -o plugin.wasm
```

The analyzer prints `info=1 warn=0 error=1 invalid=0`. The HTTP example uses
loopback and exits after its self-test. The Wasm plugin runner requires a host
with [an explicit output grant](wasm-host.md).

To build a native executable, install Clang and the system linker.

```sh
./magic build --dev examples/sandboxed_plugin.mg -o plugin
./plugin
```
