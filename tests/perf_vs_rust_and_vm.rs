pub mod common;

use common::{Engine, Project, exact, run};
use std::fs;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

const INTEGER: &str = r#"
fn main() needs { io } {
    let mut state = black_box(42)
    let mut total: i64 = 0
    let n = black_box(50000000)
    for i in 0..n {
        state = (state * 1103515245 + 12345) % 2147483647
        total += state
    }
    print(state, total)
}
"#;

const INTEGER_RS: &str = r#"
fn main() {
    let mut state = std::hint::black_box(42_i64);
    let mut total = 0_i64;
    let n = std::hint::black_box(50000000_i64);
    for _ in 0..n {
        state = (state * 1103515245 + 12345) % 2147483647;
        total += state;
    }
    println!("{state} {total}");
}
"#;

const SIEVE: &str = r#"
fn main() needs { io } {
    let n = black_box(30000000)
    let mut composite: [bool] = []
    for i in 0..n { composite.push(false) }
    let mut p = 2
    while p * p < n {
        if not composite[p] {
            let mut j = p * p
            while j < n {
                composite[j] = true
                j += p
            }
        }
        p += 1
    }
    let mut count = 0
    for k in 2..n {
        if not composite[k] { count += 1 }
    }
    print(count)
}
"#;

const SIEVE_RS: &str = r#"
fn main() {
    let n = std::hint::black_box(30000000_i64);
    let mut composite = Vec::new();
    for _ in 0..n { composite.push(false); }
    let mut p = 2_i64;
    while p * p < n {
        if !composite[p as usize] {
            let mut j = p * p;
            while j < n {
                composite[j as usize] = true;
                j += p;
            }
        }
        p += 1;
    }
    let mut count = 0_i64;
    for k in 2..n {
        if !composite[k as usize] { count += 1; }
    }
    println!("{count}");
}
"#;

const TREE: &str = r#"
struct Node { value: i64, kids: [Node] }
fn build(depth: i64, seed: i64) -> Node {
    if depth == 0 { return Node(value: seed, kids: []) }
    return Node(value: seed, kids: [build(depth - 1, seed + 1), build(depth - 1, seed + 2)])
}
fn walk(node: Node) -> i64 {
    if node.kids.len() == 0 { return node.value }
    return node.value + walk(node.kids[0]) + walk(node.kids[1])
}
fn main() needs { io } {
    let depth = black_box(17)
    let rounds = black_box(8)
    let mut total = 0
    for i in 0..rounds {
        let root = build(depth, i)
        total += walk(root)
    }
    print(total)
}
"#;

const TREE_RS: &str = r#"
struct Node { value: i64, kids: Vec<Node> }
fn build(depth: i64, seed: i64) -> Node {
    if depth == 0 { return Node { value: seed, kids: vec![] }; }
    Node { value: seed, kids: vec![build(depth - 1, seed + 1), build(depth - 1, seed + 2)] }
}
fn walk(node: &Node) -> i64 {
    if node.kids.is_empty() { return node.value; }
    node.value + walk(&node.kids[0]) + walk(&node.kids[1])
}
fn main() {
    let depth = std::hint::black_box(17_i64);
    let rounds = std::hint::black_box(8_i64);
    let mut total = 0_i64;
    for i in 0..rounds {
        let root = build(depth, i);
        total += walk(&root);
    }
    println!("{total}");
}
"#;

const MAP: &str = r#"
fn main() needs { io } {
    let counts: Map<i64, i64> = {}
    let keys = black_box(2000000)
    assert counts.reserve(keys) == Ok(true)
    let n = black_box(10000000)
    for i in 0..n { counts.add(i % keys, 1) }
    print(counts.len(), counts.get(0).unwrap_or(-1), counts.get(1234567).unwrap_or(-1), counts.get(keys - 1).unwrap_or(-1))
}
"#;

const MAP_RS: &str = r#"
fn main() {
    let mut counts = std::collections::HashMap::<i64, i64>::new();
    let keys = std::hint::black_box(2000000_i64);
    counts.reserve(keys as usize);
    let n = std::hint::black_box(10000000_i64);
    for i in 0..n { *counts.entry(i % keys).or_default() += 1; }
    println!("{} {} {} {}", counts.len(), counts[&0], counts[&1234567], counts[&(keys - 1)]);
}
"#;

const SUM: &str = r#"
fn sum_range(n: i64) -> i64 {
    let mut s: i64 = 0
    for i in 0..n { s = s + i }
    return s
}
fn main() needs { io, clock } {
    let start = clock_us()
    let answer = sum_range(1000000)
    let elapsed = clock_us() - start
    print(answer, elapsed)
}
"#;

const FIB: &str = r#"
fn fib(n: i64) -> i64 {
    if n <= 1 { return n }
    return fib(n - 1) + fib(n - 2)
}
fn main() needs { io, clock } {
    let start = clock_us()
    let answer = fib(28)
    let elapsed = clock_us() - start
    print(answer, elapsed)
}
"#;

const SHARED: &str = r#"
struct Node { value: i64, kids: [Node] }
fn leaf(n: i64) -> Node { return Node(value: n, kids: []) }
fn pair(n: i64) -> Node {
    let child = Node(value: n, kids: [leaf(n + 1), leaf(n + 2)])
    return Node(value: 0, kids: [child, child])
}
fn survivor(n: i64, first: i64) -> Node {
    let mut root = pair(n)
    let second = 1 - first
    root.kids[first].kids[0] = leaf(n + 7)
    assert root.kids[second].kids[0].value == n + 7
    root.kids[first] = leaf(-1)
    let saved = root.kids[second]
    root.kids[second] = leaf(-2)
    return saved
}
fn main() needs { io } {
    let mut total = 0
    for i in 0..4096 {
        let node = survivor(i, i % 2)
        let pressure = pair(i + 99)
        assert node.kids[0].value == i + 7 and node.kids[1].value == i + 2
        assert pressure.kids[0].kids[0].value == i + 100
        total += node.kids[0].value + node.kids[1].value
    }
    print(total)
}
"#;

static SERIAL: Mutex<()> = Mutex::new(());
const SAMPLES: usize = 7;

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn build(p: &Project, sanitize: bool) -> Command {
    let mut cmd = p.magic("build");
    for key in ["MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
        cmd.env_remove(key);
    }
    if sanitize {
        cmd.env("MAGIC_CC_SINGLE_TU", "1")
            .env("MAGIC_CC_FLAGS", "-fsanitize=address -fno-omit-frame-pointer");
    }
    let out = cmd.args(["--release", "main.mg", "-o", "app"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut app = Command::new(p.0.join("app"));
    app.current_dir(&p.0);
    if sanitize {
        let bytes = fs::read(p.0.join("app")).unwrap();
        assert!(bytes.windows(11).any(|w| w == b"__asan_init"));
        app.env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
            .env("LSAN_OPTIONS", "exitcode=23");
    }
    app
}

fn reference(p: &Project, source: &str) -> Command {
    p.write("reference.rs", source);
    let out = Command::new("rustc")
        .current_dir(&p.0)
        .args(["--edition=2024", "-O", "-C", "overflow-checks=on", "reference.rs", "-o", "reference"])
        .output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut cmd = Command::new(p.0.join("reference"));
    cmd.current_dir(&p.0);
    cmd
}

fn median(mut ns: Vec<u128>) -> u128 {
    assert_eq!(ns.len(), SAMPLES);
    ns.sort_unstable();
    ns[SAMPLES / 2]
}

fn timed(cmd: &mut Command) -> (u128, String) {
    let start = Instant::now();
    let out = cmd.output().unwrap();
    let ns = start.elapsed().as_nanos();
    assert!(out.status.success() && out.stderr.is_empty(), "{cmd:?} {out:?}");
    (ns, String::from_utf8(out.stdout).unwrap())
}

fn peak(p: &Project, app: &Command, expected: &str) -> u64 {
    let out = Command::new("/usr/bin/time").current_dir(&p.0)
        .args(["-o", "rss", "-f", "%M"]).arg(app.get_program()).output().unwrap();
    exact(Engine::Release, &out, 0, expected, "");
    let kib = fs::read_to_string(p.0.join("rss")).unwrap().trim().parse().unwrap();
    assert!(kib > 0);
    kib
}

fn compare(name: &str, magic: &str, rust: &str, expected: &str, time_limit: u128, rss_limit: Option<u64>) {
    let _guard = serial();
    let p = Project::new(magic);
    let mut apps = [build(&p, false), reference(&p, rust)];
    let mut times = [vec![], vec![]];
    for round in 0..=SAMPLES {
        for i in [round % 2, 1 - round % 2] {
            let (ns, stdout) = timed(&mut apps[i]);
            assert_eq!(stdout, expected, "{name} side={i}");
            if round > 0 { times[i].push(ns); }
        }
    }
    eprintln!("{name} Magic/Rust wall ns {times:?}");
    let [mg, rs] = times.map(median);
    eprintln!("{name} Magic/Rust median ns {mg}/{rs} ratio {:.5}", mg as f64 / rs as f64);
    if let Some(limit) = rss_limit {
        let mut high = [0; 2];
        for round in 0..3 {
            for i in [round % 2, 1 - round % 2] {
                high[i] = high[i].max(peak(&p, &apps[i], expected));
            }
        }
        eprintln!("{name} Magic/Rust peak KiB {high:?} ratio {:.5}", high[0] as f64 / high[1] as f64);
        assert!(100 * high[0] <= limit * high[1], "{name} RSS KiB {high:?} limit {limit}%");
    }
    if std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|v| v == "1") {
        assert!(100 * mg <= time_limit * rs, "{name} wall ns {mg}/{rs} limit {time_limit}%");
    }
}

#[test]
fn integer_50m() {
    compare("integer", INTEGER, INTEGER_RS, "537029935 53693250163355971\n", 100, None);
}

#[test]
fn sieve_30m() {
    compare("sieve", SIEVE, SIEVE_RS, "1857859\n", 100, Some(105));
}

#[test]
fn map_10m() {
    compare("map", MAP, MAP_RS, "2000000 5 5 5\n", 85, Some(105));
}

#[test]
fn recursive_trees() {
    compare("tree", TREE, TREE_RS, "57671676\n", 100, Some(115));
}

fn tree_total(rounds: i64) -> String {
    let mut total = 0;
    for level in 0..=17 {
        let nodes = 1_i64 << level;
        total += nodes * rounds * (rounds - 1 + 3 * level) / 2;
    }
    format!("{total}\n")
}

#[test]
fn dropped_trees_have_bounded_peak_rss() {
    let _guard = serial();
    let mut peaks = vec![];
    for rounds in [8, 32, 96] {
        let p = Project::new(&TREE.replace("black_box(8)", &format!("black_box({rounds})")));
        let app = build(&p, false);
        let expected = tree_total(rounds);
        let high = (0..3).map(|_| peak(&p, &app, &expected)).max().unwrap();
        peaks.push(high);
    }
    eprintln!("tree peak KiB after 8/32/96 rounds {peaks:?}");
    assert!(peaks[1..].iter().all(|&kib| kib <= peaks[0] + 1024), "{peaks:?}");
}

#[test]
fn shared_subtrees_survive_overwrite_and_parent_drop() {
    let _guard = serial();
    let p = Project::new(SHARED);
    for engine in [Engine::Vm, Engine::Release] {
        exact(engine, &run(&mut p.prepare(engine).unwrap(), b""), 0, "16809984\n", "");
    }
}

#[test]
fn address_and_leak_sanitizers_cover_owned_and_shared_trees() {
    let _guard = serial();
    for (source, expected) in [(TREE, "57671676\n"), (SHARED, "16809984\n")] {
        let p = Project::new(source);
        exact(Engine::Release, &run(&mut build(&p, true), b""), 0, expected, "");
    }
}

fn trap(body: &str, message: &str) {
    let p = Project::new(&format!("fn main() needs {{ io }} {{ {body} }}"));
    for engine in [Engine::Vm, Engine::Release] {
        let out = run(&mut p.prepare(engine).unwrap(), b"");
        let code = if engine == Engine::Vm { 1 } else { 101 };
        assert_eq!(out.status.code(), Some(code), "{engine:?} {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.stdout.is_empty() && err.contains(message), "{engine:?} {out:?}");
    }
}

#[test]
fn checked_integer_operations_trap() {
    let _guard = serial();
    for body in [
        "let mut x = black_box(9223372036854775806); for i in 0..3 { x += i }; print(x)",
        "print(black_box(4611686018427387904) * 2)",
        "let m: Map<i64, i64> = {}; m.add(0, black_box(9223372036854775807)); m.add(0, 1); print(1)",
    ] {
        trap(body, "integer overflow");
    }
}

#[test]
fn growing_list_checks_both_edges_and_reloads_after_pop() {
    let _guard = serial();
    let prefix = "let mut a: [bool] = []; a.push(false);";
    for (op, diagnostic) in [
        ("print(a[black_box(-1)])", "index -1 out of bounds"),
        ("a[black_box(1)] = true; print(1)", "index 1 out of bounds"),
        ("let mut b = a; let _ = b.pop(); print(a[black_box(0)])", "index 0 out of bounds"),
    ] {
        trap(&format!("{prefix} {op}"), diagnostic);
    }
}

#[test]
fn isolate_preserves_fuel_and_memory_boundaries() {
    let _guard = serial();
    let sum = SUM.split("fn main").next().unwrap();
    for iter in ["0..n", "range(n)"] {
        let p = Project::new(&format!("{}fn main() {{ assert sum_range(100) == 4950 }}", sum.replace("0..n", iter)));
        for (fuel, code, result) in [("1321", 1, "\"code\":\"fuel_exhausted\""), ("1322", 0, "\"ok\":true")] {
            let out = p.cli("isolate", &["main.mg", "--fuel", fuel, "--mem-kb", "2", "--json"], code);
            let report = String::from_utf8(out.stdout).unwrap();
            assert!(report.contains(result) && report.contains(&format!("\"fuel_used\":{fuel},")), "{report}");
        }
    }
    let p = Project::new("fn main() { let xs = range(256); assert xs[255] == 255 }");
    for (kb, code, result) in [("2", 1, "\"code\":\"arena_oom\""), ("4", 0, "\"peak_arena_bytes\":4096")] {
        let out = p.cli("isolate", &["main.mg", "--fuel", "2000", "--mem-kb", kb, "--json"], code);
        let report = String::from_utf8(out.stdout).unwrap();
        assert!(report.contains(result), "{report}");
    }
}

fn cpython(fib: bool) -> Option<Command> {
    let probe = match Command::new("python3").args(["-I", "-S", "-c", "import sys; print(sys.implementation.name)"]).output() {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("{e}"),
    };
    if !probe.status.success() || probe.stdout != b"cpython\n" { return None; }
    let workload = if fib {
        "def fib(n):\n    if n <= 1: return n\n    return fib(n-1) + fib(n-2)\n"
    } else {
        "def sum_range(n):\n    s = 0\n    for i in range(n): s = s + i\n    return s\n"
    };
    let call = if fib { "fib(28)" } else { "sum_range(1000000)" };
    let script = format!("from time import perf_counter_ns as now\n{workload}start = now()\nanswer = {call}\nelapsed = now() - start\nprint(answer, elapsed)");
    let mut cmd = Command::new("python3");
    cmd.args(["-I", "-S", "-c", &script]);
    Some(cmd)
}

fn vm_case(name: &str, source: &str, expected: &str, fib: bool) {
    let _guard = serial();
    let p = Project::new(source);
    let mut vm = p.prepare(Engine::Vm).unwrap();
    let mut python = cpython(fib);
    let mut wall = [vec![], vec![]];
    let mut pure = [vec![], vec![]];
    for round in 0..=SAMPLES {
        for i in [round % 2, 1 - round % 2] {
            let cmd = if i == 0 { &mut vm } else if let Some(cmd) = &mut python { cmd } else { continue };
            let (ns, stdout) = timed(cmd);
            let (answer, elapsed) = stdout.strip_suffix('\n').unwrap().split_once(' ').unwrap();
            assert_eq!(answer, expected, "{name} side={i}");
            let elapsed = elapsed.parse::<u128>().unwrap() * if i == 0 { 1000 } else { 1 };
            assert!(elapsed > 0 && elapsed <= ns, "{name} elapsed={elapsed} wall={ns}");
            if round > 0 {
                wall[i].push(ns);
                pure[i].push(elapsed);
            }
        }
    }
    eprintln!("{name} VM/CPython pure ns {pure:?} wall ns {wall:?}");
    let [exec, py_exec] = pure;
    let [total, py_total] = wall;
    let (exec, total) = (median(exec), median(total));
    eprintln!("{name} VM median ns pure={exec} wall={total}");
    let require_win = std::env::var_os("MAGIC_REQUIRE_CPYTHON_WIN").is_some_and(|s| s == "1");
    if python.is_some() {
        let (py_exec, py_total) = (median(py_exec), median(py_total));
        let faster = exec < py_exec && total < py_total;
        eprintln!("{name} CPython median ns pure={py_exec} wall={py_total} VM faster on both={faster}");
        if require_win { assert!(faster, "{name} must beat CPython on execution and wall time"); }
    } else {
        eprintln!("{name} CPython unavailable");
        assert!(!require_win, "CPython comparison explicitly required");
    }
    assert!(exec <= 35_000_000 && total <= 45_000_000, "{name} VM pure={exec} ns wall={total} ns");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "measure the optimized interpreter with cargo test --release")]
fn vm_sum_exclusive_range() {
    vm_case("sum 0..n", SUM, "499999500000", false);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "measure the optimized interpreter with cargo test --release")]
fn vm_sum_range_call() {
    vm_case("sum range(n)", &SUM.replace("0..n", "range(n)"), "499999500000", false);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "measure the optimized interpreter with cargo test --release")]
fn vm_recursive_fib() {
    vm_case("fib(28)", FIB, "317811", true);
}
