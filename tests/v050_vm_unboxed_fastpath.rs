pub mod common;

use common::{Engine, HOSTS, Project, exact, parity, run};
use std::process::Command;
use std::time::Instant;

const OPS: &str = r#"
fn mix(n: i64, seed: i64) -> i64 {
    let mut x = seed
    let mut total = 0
    let mut i = 0
    while i < n {
        x = wrapping_sub(wrapping_add(wrapping_mul(x, 1103515245), 12345), i)
        let v = ((x >> 7) ^ (x << 3)) | 5
        total += (v / 17) % 10007 + (x & 255)
        i += 1
    }
    return total
}
fn main() needs { io } {
    print(mix(black_box(8192), black_box(-7)))
    let x = black_box(-17)
    print(x / 5, x % 5, x % -5, x >> 63, 1 << black_box(63))
}
"#;

fn mix_expected() -> String {
    let mut x = -7_i64;
    let mut total = 0;
    for i in 0..8192 {
        x = x.wrapping_mul(1103515245).wrapping_add(12345).wrapping_sub(i);
        let v = ((x >> 7) ^ (x << 3)) | 5;
        total += (v / 17) % 10007 + (x & 255);
    }
    format!("{total}\n-3 -2 -2 -1 -9223372036854775808\n")
}

#[test]
fn signed_ops_and_wrapping_match_independent_oracle() {
    parity(&HOSTS, OPS, &mix_expected());
}

const LISTS: &str = r#"
fn main() needs { io } {
    let mut a: [i64] = [2, 3, -1, 7, 11, 17]
    let alias = a
    let mut bytes: [u8] = [1, 127, 255, 0, 8, 42]
    let mut bits: [bool] = [true, false, true, false, false, true]
    let mut i = 1
    while i < a.len() {
        a[i] = alias[i - 1] + a[i]
        i += 1
    }
    let mut j = 0
    while j < bytes.len() {
        bytes[j] = bytes[j] ^ u8(255)
        j += 1
    }
    let mut k = 0
    while k < bits.len() {
        bits[k] = not bits[k]
        k += 1
    }
    print(alias, bytes, bits)
}
"#;
const LIST_OUT: &str =
    "[2, 5, 4, 11, 22, 39] [254, 128, 0, 255, 247, 213] [false, true, false, true, true, false]\n";

#[test]
fn prefix_writes_are_visible_through_alias_and_preserve_lane_kinds() {
    parity(&HOSTS, LISTS, LIST_OUT);
}

#[test]
fn actual_unboxed_execution_is_observable_on_request() {
    for (src, answer, kinds) in [
        (OPS, mix_expected(), &["scalar"][..]),
        (LISTS, LIST_OUT.to_owned(), &["i64", "u8", "bool"][..]),
    ] {
        let p = Project::new(src);
        let out = run(
            p.magic("run").env("MAGIC_VM_TRACE_UNBOXED", "1").arg("main.mg"),
            b"",
        );
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, answer.as_bytes());
        let log = String::from_utf8(out.stderr).unwrap();
        for kind in kinds {
            assert!(
                log.lines().any(|line| line == format!("unboxed {kind}")),
                "missing executed {kind} region in {log:?}"
            );
        }
    }
}

const TRAPS: &str = r#"
fn calc(a: i64, b: i64, op: i64) -> i64 {
    let mut x = 0
    let mut i = 0
    while i < 3 {
        if op == 0 { x = a / b }
        if op == 1 { x = a % b }
        if op == 2 { x = a << b }
        if op == 3 { x = a >> b }
        if op == 4 { x = a + b }
        if op == 5 { x = a - b }
        if op == 6 { x = a * b }
        i += 1
    }
    return x
}
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let lo = black_box(-9223372036854775807) - 1
    let hi = black_box(9223372036854775807)
    if mode == "div" { print(calc(lo, -1, 0)); return }
    if mode == "rem" { print(calc(lo, -1, 1)); return }
    if mode == "zero" { print(calc(7, 0, 0)); return }
    if mode == "mod" { print(calc(7, 0, 1)); return }
    if mode == "left" { print(calc(1, 64, 2)); return }
    if mode == "right" { print(calc(-1, -1, 3)); return }
    if mode == "add" { print(calc(hi, 1, 4)); return }
    if mode == "sub" { print(calc(lo, 1, 5)); return }
    if mode == "mul" { print(calc(hi, 2, 6)); return }
    let mut a = [1, 2, 3]
    let mut b: [u8] = [1, 2, 3]
    let mut c = [false, false, false]
    let mut i = if mode == "negative" { -1 } else { 0 }
    let end = if mode == "read" or mode == "write" or mode == "bits" { 4 } else { 3 }
    if mode == "write" {
        while i < end { b[i] = u8(2); i += 1 }
    } else if mode == "bits" {
        while i < end { c[i] = true; i += 1 }
    } else {
        let mut sum = 0
        while i < end { sum += a[i]; i += 1 }
        print(sum)
    }
}
"#;

#[test]
fn loops_keep_traps_and_never_publish_partial_results() {
    let p = Project::new(TRAPS);
    for engine in HOSTS {
        let cmd = p.prepare(engine).unwrap();
        let invoke = |case: &str| {
            run(
                Command::new(cmd.get_program())
                    .current_dir(&p.0)
                    .args(cmd.get_args())
                    .arg(case),
                b"",
            )
        };
        exact(engine, &invoke("ok"), 0, "6\n", "");
        for (case, vm, native) in [
            ("div", "division by zero or overflow", "integer overflow"),
            ("rem", "modulo by zero or overflow", "integer overflow"),
            ("zero", "division by zero", "division by zero"),
            ("mod", "modulo by zero", "modulo by zero"),
            ("left", "shift amount out of range", "shift amount out of range"),
            ("right", "shift amount out of range", "shift amount out of range"),
            ("add", "overflow", "integer overflow"),
            ("sub", "underflow", "integer overflow"),
            ("mul", "overflow", "integer overflow"),
            ("read", "out of bounds", "out of bounds"),
            ("negative", "out of bounds", "out of bounds"),
            ("write", "out of bounds", "out of bounds"),
            ("bits", "out of bounds", "out of bounds"),
        ] {
            let out = invoke(case);
            let (code, msg) = if engine == Engine::Vm {
                (1, vm)
            } else {
                (101, native)
            };
            assert_eq!(out.status.code(), Some(code), "{engine:?} {case}: {out:?}");
            assert!(
                out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains(msg),
                "{engine:?} {case}: {out:?}"
            );
        }
    }
}

const MOD: &str = r#"
    let mut total = 0
    for i in 0..n { total += i % 10007 }
    print(total)
"#;
const LCG: &str = r#"
    let mut state = black_box(42)
    let mut total = 0
    for i in 0..n {
        state = (state * 1103515245 + 12345) % 2147483647
        total += state
    }
    print(state, total)
"#;
const SIEVE: &str = r#"
    let mut composite: [bool] = []
    for i in 0..n { composite.push(false) }
    let mut p = 2
    while p * p < n {
        if not composite[p] {
            let mut j = p * p
            while j < n { composite[j] = true; j += p }
        }
        p += 1
    }
    let mut count = 0
    for k in 2..n { if not composite[k] { count += 1 } }
    print(count)
"#;

fn time(cmd: &mut Command, expected: &str) -> u128 {
    let start = Instant::now();
    let out = cmd.output().unwrap();
    let ns = start.elapsed().as_nanos();
    assert!(out.status.success() && out.stderr.is_empty(), "{cmd:?} {out:?}");
    assert_eq!(out.stdout, expected.as_bytes(), "{cmd:?} {out:?}");
    ns
}

#[test]
fn vm_workloads() {
    let strict = std::env::var("MAGIC_BENCH_STRICT").as_deref() == Ok("1");
    let bench = strict || std::env::var("MAGIC_MEASURE").as_deref() == Ok("1");
    assert!(
        !bench || !cfg!(debug_assertions),
        "use cargo test --release for timing"
    );
    let n = if bench { 10_000_000 } else { 10_000 };
    let mut state = 42_i64;
    let mut total = 0_i64;
    for _ in 0..n {
        state = (state * 1103515245 + 12345) % 2147483647;
        total += state;
    }
    let lcg = format!("{state} {total}\n");
    let sum = format!("{}\n", (0..n).map(|i| i % 10007).sum::<i64>());
    let wrap = LCG.replace(
        "state * 1103515245 + 12345",
        "wrapping_add(wrapping_mul(state, 1103515245), 12345)",
    );
    let mut misses = Vec::new();
    if strict {
        let version = Command::new("python3").arg("-VV").output().unwrap();
        let runtime = String::from_utf8(version.stdout).unwrap();
        assert!(
            version.status.success()
                && runtime.starts_with("Python 3.")
                && !runtime.contains("PyPy")
                && !runtime.contains("Graal"),
            "CPython 3 required: {runtime}"
        );
        eprintln!("reference runtime {runtime}");
    }
    for (name, body, size, expected, baseline) in [
        ("mod", MOD, n, sum.as_str(), 182_743_909_u128),
        ("lcg", LCG, n, lcg.as_str(), 255_982_816),
        ("wrap", wrap.as_str(), n, lcg.as_str(), 290_274_226),
        (
            "sieve",
            SIEVE,
            n / 10,
            if bench { "78498\n" } else { "168\n" },
            190_034_438,
        ),
    ] {
        let p = Project::new(&format!(
            "fn main() needs {{ io }} {{\nlet n = black_box({size})\n{body}\n}}"
        ));
        let mut vm = p.magic("run");
        vm.arg("main.mg");
        time(&mut vm, expected);
        if !bench {
            continue;
        }
        let mut times = vec![];
        let mut refs = vec![];
        let mut reference = strict.then(|| {
            let dir = std::env::var_os("MAGIC_CPYTHON_REFS")
                .expect("set MAGIC_CPYTHON_REFS to the external reference directory");
            let mut cmd = Command::new("python3");
            let reference_name = if name == "wrap" { "lcg" } else { name };
            cmd.args(["-I", "-S", "-B"])
                .arg(std::path::PathBuf::from(dir).join(format!("{reference_name}.py")))
                .arg(size.to_string());
            time(&mut cmd, expected);
            cmd
        });
        for round in 0..5 {
            if round % 2 == 0 {
                times.push(time(&mut vm, expected));
            }
            if let Some(cmd) = reference.as_mut() {
                refs.push(time(cmd, expected));
            }
            if round % 2 != 0 {
                times.push(time(&mut vm, expected));
            }
        }
        times.sort_unstable();
        refs.sort_unstable();
        eprintln!(
            "{name} answer={} VM ns={times:?} reference ns={refs:?}",
            expected.trim()
        );
        if strict && (times[2] * 5 > baseline || times[2] >= refs[2]) {
            misses.push(name);
        }
    }
    assert!(misses.is_empty(), "VM gates failed for {misses:?}");
}
