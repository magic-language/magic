pub mod common;

use common::{ALL, Engine, Project, exact, run};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn emitted(p: &Project, mode: &str) -> String {
    p.write(
        "clang",
        r#"#!/bin/sh
set -eu
export PATH="$BASE_PATH"
for f in "$@"; do
    case "$f" in
      *.c) cp "$f" "$PWD/emitted.c" ;;
    esac
done
exec clang "$@"
"#,
    );
    fs::set_permissions(p.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let paths = std::iter::once(p.0.clone()).chain(std::env::split_paths(&path));
    let out = run(
        p.magic("build")
            .args([mode, "main.mg", "-o", "app"])
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("BASE_PATH", &path)
            .env("MAGIC_CC_SINGLE_TU", "1")
            .env("MAGIC_CC_ARCH", "none")
            .env_remove("MAGIC_CC_FLAGS")
            .env_remove("MAGIC_CC_LTO"),
        b"",
    );
    assert!(out.status.success(), "{out:?}");
    fs::read_to_string(p.0.join("emitted.c")).unwrap()
}

fn parity(src: &str, answer: &str) {
    let p = Project::new(src);
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node is required");
        exact(engine, &run(&mut cmd, b""), 0, answer, "");
    }
}

fn traps(src: &str, cases: &[(&str, &str)]) {
    let p = Project::new(src);
    for engine in ALL {
        let cmd = p.prepare(engine).expect("Node is required");
        let invoke = |case: &str| {
            run(
                Command::new(cmd.get_program())
                    .current_dir(&p.0)
                    .args(cmd.get_args())
                    .arg(case),
                b"",
            )
        };
        exact(engine, &invoke("ok"), 0, "ok\n", "");
        for &(case, reason) in cases {
            let out = invoke(case);
            let code = if engine == Engine::Vm { 1 } else { 101 };
            let marker = if engine == Engine::Wasm {
                "unreachable"
            } else {
                reason
            };
            assert_eq!(out.status.code(), Some(code), "{engine:?} {case} {out:?}");
            assert!(
                out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains(marker),
                "{engine:?} {case} {out:?}"
            );
        }
    }
}

fn compile(p: &Project, tool: &str, args: &[&str], name: &str) {
    let out = run(
        Command::new(tool).current_dir(&p.0).args(args).args(["-o", name]),
        b"",
    );
    assert!(out.status.success(), "{tool} {name} {out:?}");
}
const NESTED: &str = r#"
struct Node { value: i64, left: Option<ArenaRef<Node>>, right: Option<ArenaRef<Node>> }
fn value(x: Option<ArenaRef<Node>>) -> i64 { return match x { Some(n) => n.value, None => -1 } }
fn main() needs { io } {
    arena {
        let a = arena.alloc(Node(value: 7, left: None, right: None))
        let b = arena.alloc(Node(value: 7, left: None, right: None))
        let root = arena.alloc(Node(value: 9, left: Some(a), right: None))
        let some: Option<Option<ArenaRef<Node>>> = Some(root.left)
        let empty: Option<Option<ArenaRef<Node>>> = Some(root.right)
        let none: Option<Option<ArenaRef<Node>>> = None
        print(value(root.left), value(root.right), root.left == Some(a), root.left == Some(b))
        print(some, empty, none, empty == none, root)
    }
}
"#;
const TREE: &str = r#"
struct Node { value: i64, left: Option<ArenaRef<Node>>, right: Option<ArenaRef<Node>> }
fn walk(node: ArenaRef<Node>) -> i64 {
    let l = match node.left { Some(a) => walk(a), None => 0 }
    let r = match node.right { Some(b) => walk(b), None => 0 }
    return node.value + l + r
}
fn trees(rounds: i64, n: i64) -> i64 {
    let mut sum = 0
    for round in 0..rounds {
        arena {
            let nodes: [ArenaRef<Node>] = arena.list(n)
            for j in 0..n {
                let i = n - j - 1
                let mut l: Option<ArenaRef<Node>> = None
                let mut r: Option<ArenaRef<Node>> = None
                if i < n / 2 {
                    l = Some(nodes[n - 2 * i - 2])
                    r = Some(nodes[n - 2 * i - 3])
                }
                nodes.push(arena.alloc(Node(value: i + round, left: l, right: r)))
            }
            sum += walk(nodes[n - 1])
        }
    }
    return sum
}
fn main() needs { io } { print(trees(black_box(100), black_box(32767))) }
"#;
const STENCIL: &str = r#"
fn stencil(noalias readonly a: [i64], noalias readonly b: [i64], start: i64, n: i64) -> i64 {
    requires 0 <= start and start <= n and n < a.len() and n <= b.len() and n <= 1000000
    let mut i = start
    let mut count = 0
    while i < n {
        invariant start <= i and i <= n
        invariant 0 <= count and count <= i
        if a[i+1] > b[i] { count += 1 }
        i += 1
    }
    return count
}
fn main() needs { io } {
    let a = [1, 3, 2, 5]
    let b = [1, 3, 2]
    print(stencil(a, b, 0, 3))
}
"#;

#[test]
fn nested_options_distinguish_identity_absence_and_present_none() {
    parity(
        NESTED,
        "7 -1 true false\nSome(Some((7, None, None))) Some(None) None false (9, Some((7, None, None)), None)\n",
    );
}

#[test]
fn both_child_fields_are_real_nullable_pointers() {
    for mode in ["--dev", "--release"] {
        let p = Project::new(NESTED);
        emitted(&p, mode);
        p.write(
            "layout.c",
            r#"
#define main original_main
#include "emitted.c"
#undef main
int main(void) {
    mg_s_Node n = {0};
    _Static_assert(sizeof(n.mg_f_left) == sizeof(void *), "left size");
    _Static_assert(sizeof(n.mg_f_right) == sizeof(void *), "right size");
    _Static_assert(_Generic(n.mg_f_left, mg_s_Node *: 1, default: 0), "left pointer");
    _Static_assert(_Generic(n.mg_f_right, mg_s_Node *: 1, default: 0), "right pointer");
    _Static_assert(sizeof(void *) != 8 || sizeof(n) == 24, "Node footprint");
    if (mg_fn_value(NULL) != -1) return 1;
    n.mg_f_value = 123;
    return mg_fn_value(&n) != 123;
}
"#,
        );
        compile(&p, "clang", &["-std=c11", "-O3", "layout.c", "-lm"], "layout");
        assert!(Command::new(p.0.join("layout")).status().unwrap().success());
    }
}

fn definition<'a>(c: &'a str, name: &str) -> &'a str {
    let key = format!(" mg_fn_{name}(");
    let sig = c
        .lines()
        .find(|line| !line.starts_with(char::is_whitespace) && line.contains(&key) && line.ends_with(") {"))
        .unwrap_or_else(|| panic!("missing {name}"));
    c.split_at(c.find(sig).unwrap()).1.split_once("\n}").unwrap().0
}

fn pointers(c: &str, name: &str, element: &str, readonly: &[bool]) {
    let sig = definition(c, name).lines().next().unwrap();
    let args = sig.split_once(&format!("mg_fn_{name}(")).unwrap().1;
    let ptrs: Vec<_> = args.split(',').filter(|s| s.contains('*')).collect();
    assert_eq!(ptrs.len(), readonly.len(), "{sig}");
    for (arg, &ro) in ptrs.into_iter().zip(readonly) {
        assert!(
            arg.contains(element)
                && arg
                    .split_once('*')
                    .unwrap()
                    .1
                    .split_whitespace()
                    .any(|s| s == "restrict"),
            "{sig}"
        );
        assert_eq!(arg.contains("const"), ro, "{sig}");
    }
}

#[test]
fn readonly_data_pointers_are_disjoint_and_hot_loop_is_proved() {
    common::proof(STENCIL, "stencil", true);
    let c = emitted(&Project::new(STENCIL), "--release");
    pointers(&c, "stencil", "int64_t", &[true, true]);
    let body = definition(&c, "stencil");
    let hot = body.split_once("while (").unwrap().1;
    for marker in ["_chk(", "mg_panic", "mg_idx", "mg_get", "mg_bounds"] {
        assert!(!hot.contains(marker), "{body}");
    }
    assert!(hot.matches(".data[").count() >= 2, "{body}");
}

const MOVE: &str = r#"
fn transfer(noalias readonly src: [i64], noalias mut dst: [i64]) {
    for i in 0..src.len() { dst[i] = src[i] + 1 }
}
fn shared(readonly src: [i64], readonly other: [i64]) -> i64 { return src[0] + other[0] }
fn main() needs { io } {
    let a = [4, 8]
    let mut b = [0, 0]
    transfer(a, mut b)
    print(b, shared(a, a))
}
"#;

#[test]
fn writable_restrict_is_on_elements_and_shared_inputs_are_unqualified() {
    parity(MOVE, "[5, 9] 8\n");
    let c = emitted(&Project::new(MOVE), "--release");
    pointers(&c, "transfer", "int64_t", &[true, false]);
    assert!(
        !definition(&c, "shared")
            .lines()
            .next()
            .unwrap()
            .contains("restrict")
    );
}

#[test]
fn borrowed_byte_windows_also_expose_restricted_data() {
    let src = "fn inspect(noalias readonly b: BytesView) -> u8 { return b[0] } fn main() needs { io } { let b: [u8] = [9]; print(inspect(bytes_view(b))) }";
    let c = emitted(&Project::new(src), "--release");
    pointers(&c, "inspect", "uint8_t", &[true]);
}

#[test]
fn noalias_overlap_is_rejected_for_readers_and_writers() {
    common::rejects(
        "fn foo(noalias readonly a: [i64], readonly b: [i64]) -> i64 { return a[0] + b[0] } fn bad() needs { io } { let xs = [1]; print(foo(xs, xs)) }",
        "noalias_overlap",
    );
    for arg in ["xs", "alias"] {
        common::rejects(
            &format!(
                "fn foo(readonly a: [i64], noalias mut b: [i64]) {{ b[0] = a[0] }} fn bad() {{ let mut xs = [1]; let alias = xs; foo({arg}, mut xs) }}"
            ),
            "noalias_overlap",
        );
    }
}

#[test]
fn wide_bytes_use_all_32_lanes_and_unsigned_mask_bits() {
    let values = (0..32).map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
    let src = r#"
fn main() needs { io } {
    let src: [u8] = [88, VALUES, 99]
    let mut out: [u8] = [66, VALUES, 77]
    let a: u8x32 = u8x32.load(bytes_view(src), 1)
    let b = u8x32.splat(16)
    let m = a.lt(b)
    assert m.any() and not m.all() and m.movemask() == 65535
    assert a.eq(a).all() and not a.lt(a).any()
    assert a.eq(a).movemask() == 4294967295
    assert a.eq(u8x32.splat(31)).movemask() == 2147483648
    assert a.min(b).extract(31) == 16 and a.max(b).extract(0) == 16
    let w = (a + u8x32.splat(2)) * u8x32.splat(3) - u8x32.splat(1)
    w.store(mut out.view(1, 33), 0)
    for i in 0..32 { assert i64(out[i+1]) == i * 3 + 5 }
    print(out[0], out[1], out[32], out[33], a.extract(black_box(31)))
}
"#
    .replace("VALUES", &values);
    parity(&src, "66 5 98 77 31\n");
}

#[test]
fn wide_float_load_math_masks_and_store() {
    parity(
        r#"
fn main() needs { io } {
    let mut xs: [f32] = [99.0, -3.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, -1.0, 77.0]
    let a: f32x8 = f32x8.load(xs, 1)
    let b = f32x8.splat(2.0)
    assert a.lt(b).movemask() == 131 and a.eq(b).movemask() == 4
    assert a.eq(a).all() and a.eq(a).movemask() == 255
    assert a.lt(b).any() and not a.lt(b).all() and not a.lt(a).any()
    assert a.min(b).extract(5) == 2.0 and a.max(b).extract(7) == 2.0
    let w = a * b + b - f32x8.splat(1.0)
    w.store(mut xs, 1)
    let expected: [f32] = [99.0, -5.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0, -1.0, 77.0]
    assert xs == expected
    print(a.extract(7).to_bits(), w.extract(6).to_bits())
}
"#,
        "3212836864 1095761920\n",
    );
}

#[test]
fn wide_lane_and_window_bounds_are_checked() {
    traps(
        r#"
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let mut xs: [f32] = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]
    let v = f32x8.splat(1.0)
    if mode == "load" { print(f32x8.load(xs, black_box(1)).extract(0)) }
    if mode == "store" { v.store(mut xs, black_box(1)) }
    if mode == "lane" { print(u8x32.splat(2).extract(black_box(32))) }
    if mode == "neg" { print(v.extract(black_box(-1))) }
    if mode == "overflow" { print((u8x32.splat(255) + u8x32.splat(1)).extract(0)) }
    print("ok")
}
"#,
        &[
            ("load", "out of bounds"),
            ("store", "out of bounds"),
            ("lane", "out of bounds"),
            ("neg", "out of bounds"),
            ("overflow", "overflow"),
        ],
    );
}

#[test]
fn mixed_width_and_wrong_lane_types_are_rejected() {
    for src in [
        "fn bad(x: f32x8, y: f32x4) { let z = x + y }",
        "fn bad(xs: [i64]) { let a = u8x32.load(xs, 0) }",
        "fn bad(xs: [f32]) { f32x8.splat(1.0).store(xs, 0) }",
    ] {
        common::rejects(src, "simd_type");
    }
    common::rejects("fn bad(a: f32, b: f64) { let x = fma(a, b, b) }", "type_mismatch");
    common::rejects(
        "fn bad(a: u8, b: i64) { let x = wrapping_add(a, b) }",
        "type_mismatch",
    );
}

#[test]
fn explicit_fma_rounds_once_and_ordinary_expressions_do_not_contract() {
    let src = r#"
fn main() needs { io } {
    let a = black_box(f32_from_bits(1065353217))
    let b = black_box(f32_from_bits(1065353214))
    let c: f32 = -1.0
    let d = black_box(f64_from_bits(4607182418800017409))
    let e = black_box(f64_from_bits(4607182418800017406))
    let g: f64 = -1.0
    assert a * b + c == 0.0 and d * e + g == 0.0
    let x = fma(a, b, c)
    let y = fma(d, e, g)
    assert x != a * b + c and y != d * e + g
    let p = fma(f32x4.splat(a), f32x4.splat(b), f32x4.splat(c))
    let q = fma(f32x8.splat(a), f32x8.splat(b), f32x8.splat(c))
    let r = fma(f64x2.splat(d), f64x2.splat(e), f64x2.splat(g))
    assert p.eq(f32x4.splat(x)).all() and q.eq(f32x8.splat(x)).all() and r.eq(f64x2.splat(y)).all()
    let u = f32_from_bits(1069547520)
    let t = f32_from_bits(394264576)
    print(x.to_bits(), y.to_bits(), fma(u, a, -t).to_bits())
}
"#;
    let x = (1.0 + f32::EPSILON).mul_add(1.0 - f32::EPSILON, -1.0);
    let y = (1.0 + f64::EPSILON).mul_add(1.0 - f64::EPSILON, -1.0);
    let z = 1.5_f32.mul_add(1.0 + f32::EPSILON, -f32::from_bits(394264576));
    parity(src, &format!("{} {} {}\n", x.to_bits(), y.to_bits(), z.to_bits()));
    let c = emitted(&Project::new(src), "--release");
    assert!(c.contains("#pragma STDC FP_CONTRACT OFF"));
}

const INTS: [(&str, i128, i128); 5] = [
    ("i64", i64::MIN as i128, i64::MAX as i128),
    ("i32", i32::MIN as i128, i32::MAX as i128),
    ("u64", 0, u64::MAX as i128),
    ("u32", 0, u32::MAX as i128),
    ("u8", 0, u8::MAX as i128),
];

fn wrapping(widths: &[(&str, i128, i128)]) {
    let mut src = String::from("fn main() needs { io } {\n");
    let mut answer = String::new();
    for &(ty, lo, hi) in widths {
        src.push_str(&format!("let hi{ty}: {ty} = {hi}\nlet lo{ty}: {ty} = {lo}\nlet a{ty} = black_box(hi{ty})\nlet b{ty} = black_box(lo{ty})\nprint(wrapping_add(a{ty}, 1), wrapping_sub(b{ty}, 1), wrapping_mul(a{ty}, 2), wrapping_mul(b{ty}, 2))\n"));
        let twice = if lo < 0 { -2 } else { hi - 1 };
        answer.push_str(&format!("{lo} {hi} {twice} 0\n"));
    }
    src.push('}');
    parity(&src, &answer);
}

#[test]
fn wrapping_signed_and_unsigned_words() {
    wrapping(&INTS[..4]);
}

#[test]
fn wrapping_byte_boundaries() {
    wrapping(&INTS[4..]);
}

#[test]
fn ordinary_integer_operators_keep_overflow_checks() {
    let mut src = String::from(
        "fn main() needs { io } {\nlet mode = match args() { Ok(v) => v[0], Err(_) => \"bad\" }\n",
    );
    let mut cases = Vec::new();
    for (ty, lo, hi) in INTS {
        for (value, op, by) in [(hi, "+", 1), (lo, "-", 1), (hi, "*", 2)] {
            let id = format!("{ty}{op}");
            src.push_str(&format!(
                "if mode == \"{id}\" {{ let x: {ty} = {value}; print(black_box(x) {op} {by}) }}\n"
            ));
            cases.push(id);
        }
    }
    src.push_str("print(\"ok\")\n}");
    traps(
        &src,
        &cases.iter().map(|s| (s.as_str(), "flow")).collect::<Vec<_>>(),
    );
}

const DRIVER: &str = r#"
#define _POSIX_C_SOURCE 200809L
#ifdef MAGIC
#define main magic_entry
#include "emitted.c"
#undef main
#else
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <math.h>
#endif
static long long now_ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return 1000000000LL * t.tv_sec + t.tv_nsec;
}
static void finish(long long start, long long answer) {
    long long end = now_ns();
    printf("%lld %lld\n", answer, end - start);
}
"#;

fn sample(p: &Project, name: &str, expected: i64) -> i64 {
    let out = Command::new(p.0.join(name)).current_dir(&p.0).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{name} {out:?}");
    let fields: Vec<i64> = std::str::from_utf8(&out.stdout)
        .unwrap()
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0], expected, "{name}");
    assert!(fields[1] > 0);
    fields[1]
}

fn bench(name: &str, src: &str, driver: &str, rust: Option<&str>, answer: i64, percent: i64) {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let strict = std::env::var("MAGIC_BENCH_STRICT").as_deref() == Ok("1");
    let measure = strict || std::env::var("MAGIC_MEASURE").as_deref() == Ok("1");
    let p = Project::new(src);
    p.write("driver.c", &format!("{DRIVER}\n{driver}"));
    let flags = [
        "-std=c11",
        "-O3",
        "-march=native",
        "-ffp-contract=off",
        "driver.c",
        "-lm",
    ];
    compile(&p, "clang", &flags, "clang-ref");
    let mut names = vec!["clang-ref"];
    if let Some(source) = rust {
        p.write("oracle.rs", source);
        compile(
            &p,
            "rustc",
            &[
                "--edition=2024",
                "-Dwarnings",
                "-O",
                "-Ctarget-cpu=native",
                "oracle.rs",
            ],
            "rust-ref",
        );
        names.push("rust-ref");
    }
    for &tool in &names {
        let ns = sample(&p, tool, answer);
        eprintln!("{name} {tool} reference check {answer} in {ns} ns");
    }
    let c = emitted(&p, "--release");
    if name == "dot" {
        assert!(c.contains("#pragma STDC FP_CONTRACT OFF"));
    }
    let mut args = flags.to_vec();
    args.insert(0, "-DMAGIC");
    compile(&p, "clang", &args, "magic-kernel");
    sample(&p, "magic-kernel", answer);
    names.insert(0, "magic-kernel");
    if !measure {
        return;
    }
    let mut samples = vec![vec![]; names.len()];
    for round in 0..7 {
        for slot in 0..names.len() {
            let i = (slot + round) % names.len();
            samples[i].push(sample(&p, names[i], answer));
        }
    }
    let medians: Vec<_> = samples
        .iter_mut()
        .map(|v| {
            v.sort_unstable();
            v[3]
        })
        .collect();
    eprintln!("{name} {names:?} median ns={medians:?}, samples={samples:?}");
    if strict {
        for i in 1..names.len() {
            assert!(
                medians[0] * 100 <= percent * medians[i],
                "{name} vs {} {medians:?}",
                names[i]
            );
        }
    }
}

#[test]
fn arena_tree_benchmark() {
    bench(
        "tree",
        TREE,
        r#"
enum { N = 32767 };
#ifndef MAGIC
typedef struct Node { int64_t value; struct Node *left, *right; } Node;
static Node pool[N];
static Node *nodes[N];
static int64_t walk(const Node *node) {
    int64_t a = node->left ? walk(node->left) : 0;
    int64_t b = node->right ? walk(node->right) : 0;
    return node->value + a + b;
}
#endif
int main(void) {
    long long start = now_ns();
#ifdef MAGIC
    int64_t answer = mg_fn_trees(100, N);
#else
    int64_t answer = 0;
    for (int r = 0; r < 100; ++r) {
        Node *cursor = pool;
        for (int i = N - 1; i >= 0; --i) {
            Node *l = i < N/2 ? nodes[2*i + 1] : NULL;
            Node *h = i < N/2 ? nodes[2*i + 2] : NULL;
            *cursor = (Node){i + r, l, h};
            nodes[i] = cursor++;
        }
        answer += walk(nodes[0]);
    }
#endif
    finish(start, answer);
}
"#,
        None,
        53844372750,
        125,
    );
}

#[test]
fn million_element_stencil_benchmark() {
    bench(
        "stencil",
        STENCIL,
        r#"
enum { N = 1000000 };
static int64_t a[N], b[N];
int main(void) {
    for (int i = 0; i < N; ++i) { a[i] = i * 17 % 97; b[i] = i * 13 % 89; }
    int64_t total = 0;
    long long start = now_ns();
    for (int r = 0; r < 32; ++r) {
#ifdef MAGIC
        total += mg_fn_stencil(a, N, b, N, r, N-1);
#else
        for (int i = r; i < N-1; ++i) total += a[i+1] > b[i];
#endif
    }
    finish(start, total);
}
"#,
        Some(
            r#"
fn main() {
    let a: Vec<i64> = (0..1000000).map(|i| i * 17 % 97).collect();
    let b: Vec<i64> = (0..1000000).map(|i| i * 13 % 89).collect();
    let start = std::time::Instant::now();
    let mut total = 0_i64;
    for r in 0..32 {
        for (&x, &y) in a[r+1..].iter().zip(&b[r..]) { total += i64::from(x > y); }
    }
    let ns = start.elapsed().as_nanos();
    println!("{total} {ns}");
}
"#,
        ),
        17153844,
        115,
    );
}

const DOT: &str = r#"
fn dot(noalias readonly a: [f32], noalias readonly b: [f32]) -> i64 {
    let mut sum = f32x8.splat(0.0)
    let mut i = 0
    while i < a.len() {
        sum = fma(f32x8.load(a, i), f32x8.load(b, i), sum)
        i += 8
    }
    let mut total: f32 = 0.0
    for j in 0..8 { total = total + sum.extract(j) }
    return i64(total)
}
fn main() needs { io } {
    let a: [f32] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]
    let b: [f32] = [2.0, 1.0, 2.0, 1.0, 2.0, 1.0, 2.0, 1.0]
    print(dot(a, b))
}
"#;

#[test]
fn fused_dot_64_mib_benchmark() {
    bench(
        "dot",
        DOT,
        r#"
enum { N = 8388608 };
static float a[N], b[N];
int main(void) {
    for (int i = 0; i < N; ++i) { a[i] = i % 2; b[i] = i % 3; }
    long long start = now_ns();
#ifdef MAGIC
    int64_t answer = mg_fn_dot(a, N, b, N);
#else
    float lanes[8] = {0};
    for (int i = 0; i < N; i += 8)
        for (int j = 0; j < 8; ++j) lanes[j] = fmaf(a[i+j], b[i+j], lanes[j]);
    float answer = 0;
    for (int j = 0; j < 8; ++j) answer += lanes[j];
#endif
    finish(start, answer);
}
"#,
        Some(
            r#"
fn main() {
    let a: Vec<f32> = (0..8388608).map(|i| (i % 2) as f32).collect();
    let b: Vec<f32> = (0..8388608).map(|i| (i % 3) as f32).collect();
    let start = std::time::Instant::now();
    let mut lanes = [0_f32; 8];
    for (x,y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for j in 0..8 { lanes[j] = x[j].mul_add(y[j], lanes[j]); }
    }
    let answer = lanes.iter().sum::<f32>() as i64;
    let ns = start.elapsed().as_nanos();
    println!("{answer} {ns}");
}
"#,
        ),
        4194304,
        115,
    );
}

#[test]
fn fma_keeps_distinct_lanes_and_signed_zero_on_existing_widths() {
    parity(
        r#"
fn main() needs { io } {
    let a: [f32] = [1.0, -2.0, 3.0, -0.0]
    let b: [f32] = [4.0, 5.0, 6.0, 1.0]
    let c: [f32] = [7.0, 8.0, 9.0, -0.0]
    let v = fma(f32x4.load(a, 0), f32x4.load(b, 0), f32x4.load(c, 0))
    assert v.extract(0) == 11.0 and v.extract(1) == -2.0 and v.extract(2) == 27.0
    let d: [f64] = [1.5, 2.5]
    let w = fma(f64x2.load(d, 0), f64x2.splat(2.0), f64x2.splat(-1.0))
    assert w.extract(0) == 2.0 and w.extract(1) == 4.0
    print(v.extract(3).to_bits())
}
"#,
        "2147483648\n",
    );
}
