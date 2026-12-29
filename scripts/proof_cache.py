from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import os
import subprocess
import sys


magic, changed, root = (Path(arg).resolve() for arg in sys.argv[1:])
(root / "lib").mkdir(parents=True)
source = root / "invoice.mg"
helper = root / "lib" / "value.mg"


def write_price(value, promised):
    helper.write_text(f"fn price() -> i64 {{\n    ensures result == {promised}\n    return {value}\n}}\n")


def write_invoice(delta, promised):
    source.write_text(f"import lib/value\n\nfn main() -> i64 {{\n    ensures result == {promised}\n    return price() + {delta}\n}}\n")


def run(*args, ok=True):
    proc = subprocess.run(args, cwd=root, env=dict(os.environ, HOME=str(root)),
                          capture_output=True, timeout=15)
    assert proc.returncode == int(not ok), (args, proc.stdout, proc.stderr)
    return proc.stdout


def verify(exe, expected, hits):
    ok = expected is not None
    answers = []
    cache = root / ".cache/magic/proofs.cache"
    for flags in [[], ["--no-cache"]]:
        if flags:
            before = cache.read_bytes()
        check = json.loads(run(exe, "check", "--json", *flags, source, ok=ok))
        assert check["ok"] == ok
        proofs = check["proofs"]
        cached = {p["fn"] for p in proofs if p["cached"]}
        assert cached == (set() if flags else hits), (exe, flags, cached, hits)
        answers.append({p["fn"]: (p["passed"], p["obligations"], p["reason"]) for p in proofs})
        for mode in ["--dev", "--release", "--wasm"]:
            out = root / ("clean" if flags else "regular")
            run(exe, "build", mode, *flags, source, "-o", out, ok=ok)
            if not ok:
                continue
            if mode == "--wasm":
                value = run("node", "-e", """
const mod = new WebAssembly.Module(require("fs").readFileSync(process.argv[1]))
console.log(String(new WebAssembly.Instance(mod).exports.main()))
""", out)
            else:
                value = run(out)
            assert value.strip() == str(expected).encode(), (mode, flags, value)
        if flags:
            assert cache.read_bytes() == before
    assert answers[0] == answers[1], answers


both = {"price", "main"}
write_price(5, 5)
write_invoice(2, 7)
verify(magic, 7, set())
verify(magic, 7, both)
write_invoice(3, 7)
verify(magic, None, {"price"})
write_invoice(3, 8)
verify(magic, 8, {"price"})
write_price(6, 5)
verify(magic, None, set())
write_price(6, 6)
verify(magic, None, set())
write_invoice(3, 9)
verify(magic, 9, {"price"})
verify(magic, 9, both)
verify(changed, 9, set())
verify(changed, 9, both)


def independent(value):
    file = root / f"independent{value}.mg"
    file.write_text(f"fn main() -> i64 {{\n    ensures result == {value}\n    return {value}\n}}\n")
    result = json.loads(run(magic, "check", "--json", file))
    return result["proofs"][0]["cached"]


with ThreadPoolExecutor(max_workers=2) as pool:
    assert list(pool.map(independent, [41, 42])) == [False, False]
assert independent(41) and independent(42)
print("Cache checks passed for source edits, imports, compiler versions and parallel writers")
