from pathlib import Path
import subprocess
import sys


magic, host, work = map(Path, sys.argv[1:])
line = b"{/cart: 2, /help: 1, /shop: 2}\n"


def build(name, source, pages=1):
    file = work / f"{name}.mg"
    file.write_text(source, encoding="utf-8")
    output = file.with_suffix(".wasm")
    subprocess.run([magic, "build", "--wasm", "--mem-pages", str(pages), file, "-o", output],
                   timeout=10, check=True, stdout=subprocess.DEVNULL)
    return output


def run(*files, grant=True, pages=1, budget=len(line), error=None):
    args = [host, "--mem-pages", str(pages), "--output-bytes", str(budget), "--time-ms", "100"]
    if grant:
        args.extend(["--allow", "io"])
    result = subprocess.run([*args, *files], capture_output=True, timeout=10)
    message = result.stderr.decode("utf-8")
    assert result.returncode == int(error is not None), (files, result.returncode, message)
    if error is None:
        assert not message, message
    else:
        assert error in message, message
    return result.stdout


logs = build("routes", Path("tests/fixtures/log_counts.mg").read_text(encoding="utf-8"))
assert run(logs, logs) == line * 2
receipt = (work / "core_showcase.expected").read_bytes()
assert run(work / "core_showcase.wasm", pages=64, budget=len(receipt)) == receipt
assert run(logs, grant=False, error="io denied") == b""
assert run(work / "unused_io.wasm", grant=False) == b""
assert run(work / "host_log.wasm", pages=64) == b"123\n-9223372036854775808\n"

undeclared = build("undeclared", """
fn unused() needs { io } {
    print("unused")
}

fn main() -> i64 {
    return 42
}
""")
assert run(undeclared, logs, error="needs { io }") == line

operation = b"\x08magic.v1\x011"
unknown = work / "unknown.wasm"
unknown.write_bytes(logs.read_bytes().replace(operation, b"\x08magic.v1\x016", 1))
assert run(unknown, logs, error="unknown import magic.v1.6") == line

mixed = (work / "host_log.wasm").read_bytes()
legacy = b"\x03env\x08host_log"
left, middle, right = mixed.partition(legacy)
between, second, rest = right.partition(operation)
assert middle and second
wrong_type = work / "wrong_type.wasm"
wrong_type.write_bytes(left + second + between + middle + rest)
assert run(wrong_type, logs, error="incompatible import type") == line

spin = build("spin", """
fn main() -> i64 {
    let mut i = 0
    while true {
        i = i + 1
    }
    return i
}
""")
assert run(spin, logs, error="time limit exceeded") == line

large = build("large", 'fn main() needs { io } {\n    print("' + "é" * 30000 + '")\n}\n', pages=2)
assert run(large, logs, error="initial memory limit exceeded") == line
assert run(work / "log_counts.wasm", logs, error="memory limit exceeded") == line
full = build("full", """
fn main() needs { io } {
    let buf = StrBuf.new(65536)
    buf.push("full")
    print(buf.to_str())
}
""")
assert run(full, logs, error="memory limit exceeded") == line

text = "é" * 8
many = build("many", f'fn main() needs {{ io }} {{\n    print("{text}")\n    print("{text}")\n}}\n')
assert run(many, logs, error="output limit exceeded") == line
assert run(many, budget=34) == (text.encode() + b"\n") * 2

fresh = build("fresh", """
fn main() needs { io } {
    let buf = StrBuf.new(40000)
    buf.push("fresh")
    print(buf.to_str())
}
""")
assert run(fresh, fresh, fresh, budget=6) == b"fresh\n" * 3

ordinary = build("ordinary", """
fn main() {
    let xs = [1]
    assert xs[0] == 2
}
""")
assert run(ordinary, logs, error="unreachable") == line
print("Wasmtime passed output, import, time, memory and fresh instance checks")
