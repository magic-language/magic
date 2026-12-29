import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import json
import os
from pathlib import Path
import random
import resource
import signal
import subprocess
import tempfile
from textwrap import indent

WASM = """
const mod = new WebAssembly.Module(require("fs").readFileSync(process.argv[1]))
const { main } = new WebAssembly.Instance(mod).exports
try {
    console.log(String(main()))
} catch (e) {
    if (!(e instanceof WebAssembly.RuntimeError) || !/unreachable|divide by zero|remainder by zero|integer overflow/.test(e.message)) throw e
    console.log("trap")
}
"""


def generate(seed):
    rng = random.Random(seed)
    pick = rng.choice
    t = pick(("i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64"))
    bits = int(t[1:])
    low = -(1 << (bits - 1)) if t[0] == "i" else 0
    high = (1 << bits) + low - 1
    edge = (low, low + 1, max(low, -1), 0, 1, 2, high - 1, high)

    def number():
        return pick(edge) if rng.randrange(2) else rng.randint(low, high)

    def expr(depth):
        if depth == 0 or rng.randrange(3) == 0:
            return pick(("a", "b", t + "(0)", t + "(1)", t + "(2)"))
        return f"({expr(depth - 1)} {pick('+-*/%')} {expr(depth - 1)})"

    a, b = rng.randint(low, high), number()
    n = rng.randint(1, 9)
    idx = pick((-1, 0, n - 1, n, rng.randrange(n)))
    op = pick("+-*/%")
    prefix = ""
    data = f"let a: {t} = {a}\nlet b: {t} = {b}\n"
    family = seed % 10
    if family == 0:
        body = f"return i64(({expr(2)} {op} {expr(2)}))"
    elif family == 1:
        body = f"""let mut xs = [a, b]
let alias = xs
for i in range({n}) {{
    xs.push({t}(i))
}}
alias[{idx}] = b
return i64(xs[{pick((0, 1, n, n+1))}])"""
    elif family == 2:
        body = f"""arena {{
    let mut xs = arena.slice({n}, a)
    for i in range(xs.len()) {{
        xs[i] = {t}(i) {op} b
    }}
    return i64(xs[{idx}])
}}"""
    elif family == 3:
        prefix = f"""struct Pair {{
    x: {t}
    y: {t}
}}

fn update(mut p: Pair, old: Pair) {{
    p.x = old.y
    p.y = old.x {op} p.x
}}

"""
        body = f"""let mut p = Pair(x: a, y: b)
update(p, p)
return i64(p.{pick('xy')})"""
    elif family == 4:
        prefix = f"""fn checked(a: {t}, b: {t}) -> Result<{t}, i64> {{
    if a {pick(('<','>=','==','!='))} b {{
        return Err({-n})
    }}
    return Ok({expr(2)})
}}

fn use_value(a: {t}, b: {t}) -> Result<{t}, i64> {{
    let x = checked(a, b)?
    return Ok(x {op} a)
}}

"""
        body = """match use_value(a, b) {
    Ok(x) { return i64(x) }
    Err(e) { return e }
}"""
    elif family == 5:
        body = f"""let mut x = a
for i in range({n}) {{
    if i == {idx} {{ {pick(('break', 'continue'))} }}
    x = x {op} b
}}
return i64(x)"""
    elif family == 6:
        body = f"""let m: Map<i64, {t}> = {{}}
m.set({idx}, a)
for i in range({n}) {{
    m.add(i, b)
}}
match m.get({pick((idx, n, 0))}) {{
    Some(x) {{ return i64(x) }}
    None {{ return {n} }}
}}"""
    elif family == 7:
        body = f"""if b != 0 and a {pick('/%')} b {pick(('>=','<=','!=','=='))} a {{
    return i64({expr(2)})
}}
return i64(b)"""
    elif family == 8:
        fp = pick(("f32", "f64"))
        body = f"return i64({t}({fp}(a) {pick('+-*')} {fp}(b) / {fp}({n})))"
    else:
        body = f"""let xs = [b, a]
let i = {pick((-1, 0, 1, 2))}
if i >= 0 and i < xs.len() {{
    return i64(xs[i] {op} a)
}}
return i64(b)"""
    return prefix + "fn main() -> i64 {\n" + indent(data + body, "    ") + "\n}\n"


def call(*args, native=False):
    p = subprocess.run(args, text=True, capture_output=True, timeout=20)
    if native and p.returncode in (101, -signal.SIGILL):
        return "trap"
    if p.returncode:
        raise RuntimeError(f"{args}: {p.returncode}\n{p.stderr}{p.stdout}")
    return p.stdout.strip()


def check(seed):
    source = generate(seed)
    result = {}
    try:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "case.mg"
            src.write_text(source)
            for mode in ("dev", "release", "wasm"):
                binary = src.with_suffix("." + mode)
                call(args.magic, "build", src, "--" + mode, "-o", binary)
                value = call("node", "-e", WASM, binary) if mode == "wasm" else call(binary, native=True)
                result[mode] = value
                if value != "trap":
                    int(value)
                if value != result["dev"]:
                    raise ValueError("different outcomes")
            if args.vm:
                p = subprocess.run([args.magic, "isolate", src, "--json"], text=True, capture_output=True, timeout=20)
                vm = json.loads(p.stdout)
                if p.returncode == 1 and vm.get("code") == "runtime_error":
                    result["vm"] = "trap"
                elif p.returncode == 0 and vm["ok"]:
                    result["vm"] = vm["result"]
                else:
                    raise ValueError(p.stdout + p.stderr)
                if result["vm"] != value:
                    raise ValueError("different VM outcome")
            return value == "trap"
    except Exception as e:
        args.failures.mkdir(parents=True, exist_ok=True)
        path = args.failures / f"seed-{seed}.mg"
        path.write_text(source)
        raise SystemExit(f"seed {seed} saved to {path}\n{result}\n{e}\n{source}") from None


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Compare deterministic Magic programs on dev, release and Wasm")
    parser.add_argument("--magic", type=Path, default=Path("target/release/magic"))
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--count", type=int, default=10000)
    parser.add_argument("--jobs", type=int, choices=range(1, 7), default=1)
    parser.add_argument("--vm", action="store_true", help="also compare the local isolate")
    parser.add_argument("--failures", type=Path, default=Path("target/fuzz"))
    args = parser.parse_args()
    if args.count < 1:
        parser.error("count must be positive")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    soft, hard = resource.getrlimit(resource.RLIMIT_AS)
    limit = 4 * 1024 ** 3
    if soft == resource.RLIM_INFINITY or soft > limit:
        resource.setrlimit(resource.RLIMIT_AS, (limit, hard))
    os.environ["NODE_OPTIONS"] = "--disable-wasm-trap-handler --max-old-space-size=256"
    traps = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        for start in range(args.seed, args.seed + args.count, args.jobs):
            stop = min(start + args.jobs, args.seed + args.count)
            for future in as_completed([pool.submit(check, seed) for seed in range(start, stop)]):
                traps += future.result()
            if stop // 250 > start // 250 or stop == args.seed + args.count:
                print(f"seeds {args.seed}..{stop - 1} agree, {traps} traps", flush=True)
