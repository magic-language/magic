from pathlib import Path
import json
import subprocess
import sys


magic, work = map(Path, sys.argv[1:])
host = work / "magic-host"


def run(cmd, data=b"", status=0, out=b"", err=b""):
    got = subprocess.run(cmd, input=data, capture_output=True, timeout=10)
    assert got.returncode == status, (cmd, got.returncode, got.stderr[:400])
    if out is not None:
        assert got.stdout == out, (cmd, got.stdout[:400], got.stderr[:400])
    if err is not None:
        assert got.stderr == err, (cmd, got.stderr[:400])
    return got


def write(name, code):
    path = work / (name + ".mg")
    path.write_text(code, encoding="utf-8")
    return path


def programs(path, files=False):
    yield "vm", [magic, "run", path, "--"]
    for mode in ["dev", "release", "wasm"]:
        if files and mode == "wasm":
            return
        binary = work / (path.stem + "-" + mode)
        run([magic, "build", "--" + mode, path, "-o", binary], out=None)
        if mode != "wasm":
            yield mode, [binary]
        elif host.exists():
            yield mode, [host, "--allow", "io", "--stdin", binary, "--"]


probe = write("inputs", """
fn probe() -> Result<i64, str> needs { io } {
    let words = args()?
    let original = words.len()
    words.push("tail")
    let copy = args()?
    assert copy.len() == original
    for word in copy {
        print(word.len(), word)
    }
    let first = read_stdin()?
    assert read_stdin()? == ""
    assert eprint("done")? == 5
    return Ok(first.len())
}

fn main() needs { io } {
    match probe() {
        Ok(size) { print(size) }
        Err(message) {
            eprint(message)
            exit(27)
        }
    }
}
""")
valid = b"\x00" + "A\u007f\u0080\u07ff\u0800\ud7ff\ue000\uffff\U00010000\U0010ffff".encode() * 1024
invalid = [b"\x80", b"\xc0\x80", b"\xc2", b"\xe0\x9f\xbf", b"\xed\xa0\x80", b"\xf0\x80\xaf\x80",
           b"\xf4\x90\x80\x80", b"\xf5\x80\x80\x80", b"\xff", b"x" * 8191 + b"\xe2\x82"]
for mode, cmd in programs(probe):
    run([*cmd, "", "--json", "猫", "a b"], valid, out="0 \n6 --json\n3 猫\n3 a b\n".encode() + f"{len(valid)}\n".encode(), err=b"done\n")
    run(cmd, out=b"0\n", err=b"done\n")
    run([*cmd, b"\xff"], status=27, err=b"invalid UTF-8\n")
    for data in invalid:
        run(cmd, data, 27, err=b"invalid UTF-8\n")

scores = Path("tests/fixtures/scores.mg")
run([magic, "fmt", "--check", scores], out=None)
run([magic, "test", scores], out=None)
for mode, cmd in programs(scores):
    rows = "Mia,-1\r\n\nZoë,8\nAda,8\n".encode()
    run(cmd, rows, out="8 Ada\n8 Zoë\n-1 Mia\n".encode())
    run([*cmd, "--names"], rows, out="Ada\nZoë\nMia\n".encode())
    run([*cmd, "--json"], rows, 2, err=b"usage: scores [--names]\n")
    run(cmd, b"Leo,12\nAli,x\n", 2, err=b"line 2 expected name,points\n")
    run(cmd, b"A,1,2\n", 2, err=b"line 1 expected name,points\n")

files = write("round_trip", """
fn round_trip() -> Result<i64, str> needs { io, fs } {
    let argv = args()?
    let a = argv[0]
    let b = argv[1]
    let source = read_stdin()?
    assert fs_read_text(argv[2]) == Err("invalid UTF-8")
    assert fs_write_text(argv[3], "ignored") == Err("cannot open file")
    assert fs_append_text(argv[3], "ignored") == Err("cannot open file")
    assert fs_read_text(argv[3]) == Err("cannot read text")
    assert fs_exists(a)? == false
    assert fs_read_text(a) == Err("cannot open file")
    assert fs_rename(a, b) == Err("cannot rename file")
    assert fs_write_text(a, "discard me")? == 10
    if source.byte_at(0) == 0 {
        let invalid = a.concat(source.slice(0, 1))
        assert fs_exists(invalid) == Err("cannot check file")
        assert fs_read_text(invalid) == Err("cannot open file")
        assert fs_write_text(invalid, "unexpected") == Err("cannot open file")
        assert fs_read_text(a)? == "discard me"
    }
    assert fs_write_text(a, source)? == source.len()
    assert fs_append_text(a, "猫")? == 3
    assert fs_rename(a, b)?
    assert fs_exists(b)?
    assert fs_exists(a)? == false
    let text = fs_read_text(b)?
    assert text == f"{source}猫"
    return Ok(text.len())
}

fn main() needs { io, fs } {
    match round_trip() {
        Ok(n) { print(n) }
        Err(message) {
            eprint(message)
            exit(3)
        }
    }
}
""")
bad = work / "invalid.bin"
bad.write_bytes(b"bad\xff")
for mode, cmd in programs(files, files=True):
    a = work / ("stage " + mode)
    b = work / ("数据 " + mode)
    for data in (valid, b"", b"short\n"):
        run([*cmd, a, b, bad, work], data, out=f"{len(data) + 3}\n".encode())
        assert not a.exists() and b.read_bytes() == data + "猫".encode()
denied = run([magic, "build", "--wasm", files, "-o", work / "unused.wasm"], status=1, err=None)
assert b"wasm_capability_denied" in denied.stderr

isolated = write("local_only", """
fn main() needs { io } {
    assert args() == Err("arguments unavailable")
    assert read_stdin() == Err("stdin unavailable")
    assert eprint("hidden") == Err("stderr unavailable")
    exit(0)
}

test "exit cannot end the test runner" {
    exit(0)
}

test "later tests still run" {
    assert true
}
""")
result = run([magic, "isolate", isolated, "--json", "--allow", "io"], b"local", 1, out=None)
assert json.loads(result.stdout)["code"] == "program_exit", result.stdout
tests = run([magic, "test", isolated], status=1, out=None, err=None)
assert b"1 passed, 1 failed" in tests.stdout + tests.stderr, tests

chain = write("inline_cycle", """
enum Chain {
    Node(i64, Chain)
    Empty
}

fn main() -> i64 {
    let value = Chain.Empty
    match value {
        Node(n, rest) { return n }
        Empty { return 0 }
    }
}
""")
for mode in ["dev", "release", "wasm"]:
    fail = run([magic, "build", "--" + mode, chain, "-o", work / "unused"], status=1, err=None)
    assert b"Chain" in fail.stderr and b"recursive" in fail.stderr, fail.stderr

early = write("early_exit", """
fn main() needs { io } {
    for i in range(64) {
        exit(201)
    }
    assert false
}
""")
for mode, cmd in programs(early):
    run(cmd, status=201)

if host.exists():
    wasm = work / "inputs-wasm"
    limited = work / "early-fuel.wasm"
    run([magic, "build", "--wasm", "--fuel", "2", early, "-o", limited], out=None)
    run([host, "--allow", "io", limited], status=201)
    run([host, "--allow", "io", wasm], b"private", 27, err=b"stdin unavailable\n")
    run([host, "--allow", "io", "--stdin", wasm, wasm], b"first", out=b"5\n5\n", err=b"done\ndone\n")
    run([host, "--allow", "io", wasm, work / "scores-wasm"], status=27, err=b"stdin unavailable\n" * 2)
    failed = run([host, "--allow", "io", "--stdin", "--output-bytes", "6", wasm], status=1, err=None)
    assert b"output limit exceeded" in failed.stderr
    denied = run([host, wasm], status=1, err=None)
    assert b"io denied" in denied.stderr
    oom = run([host, "--allow", "io", "--stdin", wasm], b"a" * (4 * 1024 * 1024), 1, err=None)
    assert b"memory limit exceeded" in oom.stderr, oom.stderr

print("Command-line I/O, error handling, exit status and payload diagnostics passed")
