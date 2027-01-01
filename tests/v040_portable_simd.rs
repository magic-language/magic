#![forbid(unsafe_code)]

pub mod common;

use common::{ALL, Engine, Project, exact, run};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn compiled(p: &Project, release: bool) -> String {
    p.write("clang", r#"#!/bin/sh
set -eu
export PATH="$ORIGINAL_PATH"
for file in "$@"; do
    case "$file" in
        *.c) cp "$file" "$PWD/emitted.c" ;;
    esac
done
exec clang "$@"
"#);
    fs::set_permissions(p.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let paths = std::iter::once(p.0.clone()).chain(std::env::split_paths(&path));
    let mode = if release { "--release" } else { "--dev" };
    let out = run(p.magic("build")
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("ORIGINAL_PATH", &path)
        .env("MAGIC_CC_SINGLE_TU", "1")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_CC_FLAGS")
        .env_remove("MAGIC_CC_LTO")
        .args([mode, "main.mg", "-o", "app"]), b"");
    assert!(out.status.success(), "{out:?}");
    fs::read_to_string(p.0.join("emitted.c")).unwrap()
}

fn parity(source: &str, expected: &str) {
    let p = Project::new(source);
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node is required to run Wasm");
        exact(engine, &run(&mut cmd, b""), 0, expected, "");
    }
}

fn traps(source: &str, cases: &[(&str, &str)], control: &str) {
    let p = Project::new(source);
    common::accepts(source);
    for engine in ALL {
        let base = p.prepare(engine).expect("Node is required to run Wasm");
        let invoke = |mode: &str| run(Command::new(base.get_program())
            .current_dir(&p.0).args(base.get_args()).arg(mode), b"");
        exact(engine, &invoke("ok"), 0, control, "");
        for &(mode, reason) in cases {
            let out = invoke(mode);
            let code = if engine == Engine::Vm { 1 } else { 101 };
            let marker = if engine == Engine::Wasm { "unreachable" } else { reason };
            assert_eq!(out.status.code(), Some(code), "{engine:?} {mode}: {out:?}");
            assert!(out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains(marker),
                "{engine:?} {mode}: {out:?}");
        }
    }
}

fn block(s: &str) -> &str {
    let offset = s.find('{').expect("missing C block");
    let mut depth = 0;
    for (i, byte) in s.bytes().enumerate().skip(offset) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 { return &s[offset + 1..i]; }
            }
            _ => {}
        }
    }
    panic!("unclosed C block");
}

fn function<'a>(c: &'a str, name: &str) -> &'a str {
    let key = format!(" mg_fn_{name}(");
    let line = c.lines().find(|s| s.contains(&key) && s.trim_end().ends_with(") {")
        && !s.starts_with(char::is_whitespace)).unwrap_or_else(|| panic!("missing definition of {name}"));
    block(&c[c.find(line).unwrap()..])
}

#[test]
fn byte_lanes_masks_and_typed_values_have_identical_outputs() {
    parity(r#"
fn shift(v: u8x16) -> u8x16 {
    return (v + u8x16.splat(2)) * u8x16.splat(3) - u8x16.splat(1)
}
fn main() needs { io } {
    let src: [u8] = [99, 9, 2, 9, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 9, 55]
    let v: u8x16 = u8x16.load(src, 1)
    let k = u8x16.splat(9)
    let m = v.eq(k)
    assert m.any() and not m.all()
    assert v.eq(v).all() and not v.lt(u8x16.splat(1)).any()
    assert v.eq(v).movemask() == 65535
    assert v.lt(k).movemask() == 250
    assert v.min(k).extract(14) == 9 and v.max(k).extract(1) == 9
    let w = shift(v)
    print(m.movemask(), w.extract(0), w.extract(1), w.extract(14), w.extract(15))
}
"#, "33029 32 11 50 32\n");
}

#[test]
fn signed_and_float_vectors_round_trip_unaligned_slices() {
    parity(r#"
fn main() needs { io } {
    let xs: [i64] = [101, -7, 0, 3, 10, 88]
    let a: i64x4 = i64x4.load(xs, 1)
    let b = i64x4.splat(2)
    let mut ys = [91, 0, 0, 0, 0, 92]
    let z = (a * b + b) - i64x4.splat(1)
    z.store(mut ys, 1)
    assert ys == [91, -13, 1, 7, 21, 92]
    assert a.lt(b).movemask() == 3 and a.max(b).extract(0) == 2
    assert a.min(b).extract(3) == 2 and a.eq(a).all()
    let p: [f32] = [0.0, 1.5, 2.0, 3.5, 4.0]
    let f: f32x4 = f32x4.load(p, 1)
    let mut q: [f32] = [9.0, 9.0, 9.0, 9.0, 9.0]
    let g = f * f32x4.splat(2.0) + f32x4.splat(1.0)
    g.store(mut q, 0)
    assert q[0] == 4.0 and q[1] == 5.0 and q[2] == 8.0 and q[3] == 9.0 and q[4] == 9.0
    assert f.lt(f32x4.splat(3.0)).movemask() == 3
    let mut r: [f64] = [8.0, 3.25, -2.5, 7.0]
    let d: f64x2 = f64x2.load(r, 1)
    let e = d * f64x2.splat(2.0) - f64x2.splat(0.5)
    e.store(mut r, 1)
    assert r[0] == 8.0 and r[1] == 6.0 and r[2] == -5.5 and r[3] == 7.0
    print(z.extract(black_box(2)), g.extract(0).to_bits(), e.lt(d).movemask())
}
"#, "7 1082130432 2\n");
}

#[test]
fn borrowed_windows_are_relative_and_loaded_values_own_their_bits() {
    parity(r#"
fn snapshot(xs: [u8]) -> u8x16 {
    let view = bytes_view(xs).slice(1, 18)
    return u8x16.load(view, 1)
}
fn main() needs { io } {
    let mut src: [u8] = [44, 55, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 66]
    let a = snapshot(src)
    src[2] = 77
    a.store(mut src.view(1, 18), 0)
    assert src[0] == 44 and src[1] == 0 and src[16] == 15 and src[17] == 15 and src[18] == 66
    let mut dst = [8, 2, 4, 6, 7, 9, 11]
    let b = i64x4.load(dst.view(1, 6), 1)
    b.store(mut dst.view(1, 6), 0)
    print(a.extract(0), dst[0], dst[1], dst[2], dst[3], dst[4], dst[5], dst[6])
}
"#, "0 8 4 6 7 9 9 11\n");
}

#[test]
fn ieee_nan_signed_zero_and_f32_rounding_are_bit_exact() {
    parity(r#"
fn main() needs { io } {
    let nan = f64x2.splat(f64_from_bits(9221120237041090561))
    let a = f64x2.splat(-0.0)
    let b = f64x2.splat(0.0)
    assert not nan.eq(nan).any() and not nan.lt(a).any()
    assert nan.min(a).eq(b).all() and b.max(nan).eq(b).all()
    let x = f32x4.splat(f32(black_box(16777216)))
    let y = x + f32x4.splat(1.0) - x
    assert y.eq(f32x4.splat(0.0)).all()
    print(b.min(a).extract(0).to_bits(), a.max(b).extract(1).to_bits(), y.extract(3).to_bits())
}
"#, "9223372036854775808 0 0\n");
}

#[test]
fn full_width_bounds_and_checked_lane_arithmetic_trap() {
    traps(r#"
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let mut xs = [2, 3, 4, 5, 6]
    let v = i64x4.load(xs, 1)
    if mode == "read" { print(i64x4.load(xs, black_box(2)).extract(0)); return }
    if mode == "negative" { print(i64x4.load(xs, black_box(-1)).extract(1)); return }
    if mode == "huge" { v.store(mut xs, black_box(9223372036854775807)) }
    if mode == "write" { v.store(mut xs, black_box(2)) }
    if mode == "window" { v.store(mut xs.view(1, 4), 0) }
    if mode == "view" { print(i64x4.load(xs.view(0, 3), 0).extract(0)); return }
    if mode == "lane" { print(v.extract(black_box(4))); return }
    if mode == "minus" { print(v.extract(black_box(-1))); return }
    if mode == "byte" { print((u8x16.splat(255) + u8x16.splat(1)).extract(0)); return }
    if mode == "overflow" {
        let w = i64x4.load([0, 0, 0, 9223372036854775807], 0)
        print((w + v).extract(0))
        return
    }
    print(v.extract(3))
}
"#, &[("read","out of bounds"), ("negative","out of bounds"), ("huge","out of bounds"),
    ("write","out of bounds"), ("view","out of bounds"), ("window","out of bounds"),
    ("lane","out of bounds"), ("minus","out of bounds"), ("byte","overflow"), ("overflow","overflow")], "6\n");
}

#[test]
fn lane_width_mask_and_mutability_mismatches_are_static_errors() {
    for src in [
        "fn bad(x: i64x4, y: f32x4) { let z = x + y }",
        "fn bad(xs: [i64]) { let v = u8x16.load(xs, 0) }",
        "fn bad(x: i64x4) { let y: i64 = x.eq(x) }",
        "fn bad(x: f32x4) { let y = x.extract(1.5) }",
        "fn bad(x: i64x4) { let y = x.any() }",
        "fn bad(v: BytesView) { u8x16.splat(3).store(mut v, 0) }",
        "fn bad(mut xs: [i64]) { i64x4.splat(3).store(xs, 0) }",
    ] {
        common::rejects(src, "simd_type");
    }
    common::rejects("fn bad(readonly xs: [i64]) { i64x4.splat(1).store(mut xs, 0) }", "readonly_mutation");
}

const ALLOC_AUDIT: &str = r#"
#include <stdlib.h>
static volatile unsigned long heap_calls;
static void *count_malloc(size_t n) { ++heap_calls; return malloc(n); }
static void *count_calloc(size_t n, size_t z) { ++heap_calls; return calloc(n,z); }
static void *count_realloc(void *p, size_t n) { ++heap_calls; return realloc(p,n); }
static void *count_aligned_alloc(size_t a, size_t n) { ++heap_calls; return aligned_alloc(a,n); }
#define malloc count_malloc
#define calloc count_calloc
#define realloc count_realloc
#define aligned_alloc count_aligned_alloc
"#;

fn instrument(p: &Project, c: &str) {
    let source = format!("#define _GNU_SOURCE\n{ALLOC_AUDIT}\n{c}");
    p.write("emitted.c", &source);
}

const DRIVER: &str = r#"
#define _POSIX_C_SOURCE 200809L
#ifdef MAGIC
#define main magic_program_main
#include "emitted.c"
#undef main
#else
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#endif
static long long now_ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return t.tv_sec * 1000000000LL + t.tv_nsec;
}
static int strict;
static long long start;
static void begin(void) {
    strict = getenv("MEASURE") != NULL;
    if (strict) start = now_ns();
}
static void finish(long long answer) {
    long long ns = strict ? now_ns() - start : 0;
    printf("%lld %lld\n", answer, ns);
}
"#;

fn bench(p: &Project, c: &str, rust: &str, expected: i64) {
    p.write("driver.c", &format!("{DRIVER}\n{c}"));
    p.write("reference.rs", rust);
    for (name, compiler, args) in [
        ("magic", "clang", &["-std=c11", "-O3", "-ffp-contract=off", "-DMAGIC", "driver.c", "-lm"][..]),
        ("c", "clang", &["-std=c11", "-O3", "-ffp-contract=off", "driver.c", "-lm"][..]),
        ("rust", "rustc", &["--edition=2024", "-O", "-Dwarnings", "reference.rs"][..]),
    ] {
        let out = run(Command::new(compiler).current_dir(&p.0).args(args).args(["-o", name]), b"");
        assert!(out.status.success(), "{name}: {out:?}");
    }
    let strict = std::env::var("MAGIC_BENCH_STRICT").as_deref() == Ok("1");
    let mut ns = [Vec::new(), Vec::new(), Vec::new()];
    for round in 0..=if strict { 7 } else { 0 } {
        for slot in 0..3 {
            let i = (round + slot) % 3;
            let name = ["magic", "c", "rust"][i];
            let mut cmd = Command::new(p.0.join(name));
            cmd.current_dir(&p.0).env_remove("MEASURE");
            if round != 0 { cmd.env("MEASURE", "1"); }
            let out = run(&mut cmd, b"");
            assert!(out.status.success() && out.stderr.is_empty(), "{name}: {out:?}");
            let fields: Vec<i64> = std::str::from_utf8(&out.stdout).unwrap()
                .split_whitespace().map(|x| x.parse().unwrap()).collect();
            assert_eq!(fields.len(), 2, "{name}: {out:?}");
            assert_eq!(fields[0], expected, "{name}");
            if round != 0 {
                assert!(fields[1] > 0, "{name}: {out:?}");
                ns[i].push(fields[1]);
            } else {
                assert_eq!(fields[1], 0);
            }
        }
    }
    if strict {
        let medians = ns.map(|mut v| { v.sort_unstable(); v[3] });
        let [magic, c, rust] = medians;
        eprintln!("median ns Magic={magic} C={c} Rust={rust}");
        assert!(magic <= 2 * c && magic <= 2 * rust, "{medians:?}");
    }
}

const KERNELS: &str = r#"
fn scan(xs: [u8]) -> i64 {
    let mut sum = 0
    let mut i = 0
    let needle = u8x16.splat(123)
    while i < xs.len() {
        let block = u8x16.load(xs, i)
        sum += block.eq(needle).movemask()
        i += 16
    }
    return sum
}
fn dot(a: [f32], b: [f32]) -> i64 {
    let mut acc = f32x4.splat(0.0)
    let mut i = 0
    while i < a.len() {
        acc = acc + f32x4.load(a, i) * f32x4.load(b, i)
        i += 4
    }
    return i64(acc.extract(0) + acc.extract(1) + acc.extract(2) + acc.extract(3))
}
fn wide(xs: [i64], mut dst: [i64]) {
    let x = i64x4.load(xs, 0) + i64x4.splat(3)
    x.store(mut dst, 0)
}
fn doubles(xs: [f64], mut dst: [f64]) {
    let x = f64x2.load(xs, 0) * f64x2.splat(3.0)
    x.store(mut dst, 0)
}
fn main() needs { io } {
    let bytes_in: [u8] = [123, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 123]
    let a: [f32] = [1.0, 2.0, 3.0, 4.0]
    let mut ints = [0, 0, 0, 0]
    let mut floats: [f64] = [0.0, 0.0]
    wide([1, 2, 3, 4], mut ints)
    doubles([1.0, 2.0], mut floats)
    print(scan(bytes_in), dot(a, a), ints[3], i64(floats[1]))
}
"#;

#[test]
fn clang_vectors_are_used_in_live_code_and_do_not_allocate() {
    let p = Project::new(KERNELS);
    let c = compiled(&p, true);
    exact(Engine::Release, &run(&mut Command::new(p.0.join("app")), b""), 0, "32769 30 7 6\n", "");
    let compact: String = c.split_whitespace().collect();
    for (elem, lanes) in [("uint8_t",16), ("int64_t",4), ("float",4), ("double",2)] {
        assert!(compact.split(';').any(|s| s.contains(&format!("typedef{elem}"))
            && s.contains(&format!("ext_vector_type({lanes})"))), "{elem} x {lanes}");
    }
    for name in ["scan", "dot", "wide", "doubles"] {
        let body = function(&c, name);
        for allocation in ["malloc(", "calloc(", "realloc(", "aligned_alloc(", "mg_arena_bump(", "mg_small_alloc(", "_alloc("] {
            assert!(!body.contains(allocation), "{name}: {body}");
        }
    }
    p.write("expose.c", r#"
#include "emitted.c"
int64_t probe_scan(mg_slice_u8 a) { return mg_fn_scan(a); }
int64_t probe_dot(mg_slice_f32 a, mg_slice_f32 b) { return mg_fn_dot(a,b); }
void probe_wide(mg_slice_i64 a, mg_slice_i64 *b) { mg_fn_wide(a,b); }
void probe_doubles(mg_slice_f64 a, mg_slice_f64 *b) { mg_fn_doubles(a,b); }
"#);
    let out = run(Command::new("clang").current_dir(&p.0).args(["-O2", "-ffp-contract=off",
        "-fno-vectorize", "-fno-slp-vectorize", "-S", "-emit-llvm", "expose.c", "-o", "kernels.ll"]), b"");
    assert!(out.status.success(), "{out:?}");
    let ir = fs::read_to_string(p.0.join("kernels.ll")).unwrap();
    for (op, ty) in [("icmp eq", "<16 x i8>"), ("fmul", "<4 x float>"), ("fadd", "<4 x float>"),
        ("add", "<4 x i64>"), ("fmul", "<2 x double>")] {
        assert!(ir.lines().any(|s| s.contains(op) && s.contains(ty)), "missing {op} {ty}");
    }
    instrument(&p, &c);
    p.write("alloc.c", r#"
#define main magic_program_main
#include "emitted.c"
#undef main
int main(void) {
    int64_t src[4] = {1,2,3,4}, dst[4] = {0};
    double a[2] = {1,2}, b[2] = {0};
    mg_slice_i64 x = {.data=dst,.len=4};
    mg_slice_f64 y = {.data=b,.len=2};
    mg_fn_wide((mg_slice_i64){.data=src,.len=4}, &x);
    mg_fn_doubles((mg_slice_f64){.data=a,.len=2}, &y);
    if (heap_calls || mg_arena_pos || dst[3] != 7 || b[1] != 6.0) abort();
}
"#);
    let out = run(Command::new("clang").current_dir(&p.0)
        .args(["-std=c11", "-O3", "alloc.c", "-lm", "-o", "alloc"]), b"");
    assert!(out.status.success(), "{out:?}");
    exact(Engine::Release, &run(&mut Command::new(p.0.join("alloc")), b""), 0, "", "");
}

fn kernel_bench(c: &str, rust: &str, expected: i64) {
    let p = Project::new(KERNELS);
    let source = compiled(&p, true);
    instrument(&p, &source);
    bench(&p, c, rust, expected);
}

#[test]
fn scan_64_mib_matches_clang_and_rust_without_allocating() {
    let c = r#"
enum { N = 64 * 1024 * 1024 };
static uint8_t xs[N];
int main(void) {
    for (int i = 0; i < N; ++i) xs[i] = i % 251;
    int64_t sum = 0;
    begin();
#ifdef MAGIC
    sum = mg_fn_scan((mg_slice_u8){.data=xs, .len=N});
    if (heap_calls || mg_arena_pos) abort();
#else
    for (int i = 0; i < N; i += 16) {
        unsigned mask = 0;
        for (int j = 0; j < 16; ++j) mask |= (xs[i+j] == 123) << j;
        sum += mask;
    }
#endif
    finish(sum);
}
"#;
    let rust = r#"
fn main() {
    let xs: Vec<u8> = (0..64 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let start = std::env::var_os("MEASURE").map(|_| std::time::Instant::now());
    let mut sum = 0i64;
    for block in xs.chunks_exact(16) {
        let mut mask = 0u32;
        for (i, &x) in block.iter().enumerate() { mask |= u32::from(x == 123) << i; }
        sum += i64::from(mask);
    }
    let ns = start.map_or(0, |t| t.elapsed().as_nanos());
    println!("{sum} {ns}");
}
"#;
    let expected = (123..64 * 1024 * 1024).step_by(251).map(|i| 1i64 << (i % 16)).sum();
    kernel_bench(c, rust, expected);
}

#[test]
fn dot_64_mib_matches_clang_and_rust_without_allocating() {
    let c = r#"
enum { N = 8 * 1024 * 1024 };
static float a[N], b[N];
int main(void) {
    for (int i = 0; i < N; ++i) { a[i] = i % 2; b[i] = i % 3; }
    begin();
#ifdef MAGIC
    int64_t sum = mg_fn_dot((mg_slice_f32){.data=a, .len=N}, (mg_slice_f32){.data=b, .len=N});
    if (heap_calls || mg_arena_pos) abort();
#else
    float acc[4] = {0};
    for (int i = 0; i < N; i += 4)
        for (int j = 0; j < 4; ++j) acc[j] += a[i+j] * b[i+j];
    int64_t sum = (int64_t)(acc[0] + acc[1] + acc[2] + acc[3]);
#endif
    finish(sum);
}
"#;
    let rust = r#"
fn main() {
    let n = 8 * 1024 * 1024;
    let a: Vec<f32> = (0..n).map(|i| (i % 2) as f32).collect();
    let b: Vec<f32> = (0..n).map(|i| (i % 3) as f32).collect();
    let start = std::env::var_os("MEASURE").map(|_| std::time::Instant::now());
    let mut acc = [0f32; 4];
    for (x, y) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for j in 0..4 { acc[j] += x[j] * y[j]; }
    }
    let sum = acc.into_iter().sum::<f32>() as i64;
    let ns = start.map_or(0, |t| t.elapsed().as_nanos());
    println!("{sum} {ns}");
}
"#;
    let n = 8 * 1024 * 1024;
    let expected = n / 6 * 3 + [0, 0, 1, 1, 1, 1][(n % 6) as usize];
    kernel_bench(c, rust, expected);
}

