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

const STENCIL: &str = r#"
fn stencil(xs: [i64], start: i64, n: i64) -> i64 {
    requires start >= 0 and start <= n and n < xs.len() and n <= 1000000
    let mut i = start
    let mut sum = 0
    while i < n {
        invariant start <= i and i <= n
        invariant 0 <= sum and sum <= i
        if xs[i + 1] > xs[i] { sum += 1 }
        i += 1
    }
    return sum
}
"#;

const PREFIX: &str = r#"
fn prefix(mut xs: [i64], n: i64) -> i64 {
    requires n >= 0 and n <= xs.len() and n <= 1000000
    let mut i = 0
    let mut sum = 0
    while i < n {
        invariant 0 <= i and i <= n
        invariant 0 <= sum and sum <= i
        if xs[i] > 0 { sum += 1 }
        xs[i] = sum
        i += 1
    }
    return sum
}
fn main() needs { io } {
    let mut xs = [1, -3, 2, 4]
    print(prefix(mut xs, 4))
    print(xs[0], xs[1], xs[2], xs[3])
}
"#;

const UNPROVED: &str = r#"
fn accumulate(xs: [i64], start: i64, n: i64, seed: i64) -> i64 {
    let mut i = start
    let mut sum = seed
    while i < n {
        sum += xs[i]
        i += 1
    }
    return sum
}
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let xs = [1, 3]
    if mode == "low" { print(accumulate(xs, black_box(-1), 1, 0)); return }
    if mode == "high" { print(accumulate(xs, 0, black_box(3), 0)); return }
    if mode == "add" { print(accumulate(xs, 0, 1, black_box(9223372036854775807))); return }
    print(accumulate(xs, 0, 2, 0))
}
"#;

fn stencil_app() -> String {
    format!("{STENCIL}\nfn main() needs {{ io }} {{ print(stencil([1, 3, 2, 4], 0, 3)) }}")
}

fn hot<'a>(c: &'a str, name: &str) -> &'a str {
    let f = function(c, name);
    let start = f.find("while (").or_else(|| f.find("for (")).expect("no loop in kernel");
    block(&f[start..])
}

fn proved(source: &str, name: &str) {
    let report = common::proof(source, name, true);
    assert!(!report.contains("\"obligations\":0"), "{report}");
}

fn elided(c: &str, name: &str) {
    let kernel = function(c, name);
    assert!(name == "main" || kernel.contains("requires "), "{kernel}");
    let body = hot(c, name);
    for check in ["mg_idx_chk", "mg_checked_index", "mg_slice_get_", "mg_slice_store_",
        "mg_slice_elem_ptr_", "mg_add_i64_chk", "mg_add_chk", "__builtin_add_overflow",
        "mg_panic", "out of bounds", "integer overflow"] {
        assert!(!body.contains(check), "found {check} in {name}: {body}");
    }
    assert!(body.matches('[').count() >= 2 && body.contains('+'), "{body}");
}

#[test]
fn release_proves_adjacent_reads_and_count_on_one_source_line() {
    let src = stencil_app();
    proved(&src, "stencil");
    parity(&src, "2\n");
    let p = Project::new(&src);
    let c = compiled(&p, true);
    elided(&c, "stencil");
    if !function(&c, "main").contains("mg_fn_stencil(") { elided(&c, "main"); }
}

#[test]
fn release_proves_both_prefix_read_and_write() {
    proved(PREFIX, "prefix");
    parity(PREFIX, "3\n1 1 2 3\n");
    elided(&compiled(&Project::new(PREFIX), true), "prefix");
}

fn retained(body: &str) {
    assert!(["mg_idx_chk", "mg_checked_index", "mg_slice_get_i64"].iter().any(|s| body.contains(s)), "{body}");
    assert!(body.contains("mg_add_chk(") || body.contains("mg_add_i64_chk("), "{body}");
}

#[test]
fn dev_preserves_runtime_guards_even_with_z3() {
    let c = compiled(&Project::new(&stencil_app()), false);
    retained(hot(&c, "stencil"));
}

#[test]
fn unproved_sites_in_same_unit_keep_bounds_and_add_checks_and_trap() {
    let src = format!("{STENCIL}\n{UNPROVED}");
    proved(&src, "stencil");
    let c = compiled(&Project::new(&src), true);
    retained(hot(&c, "accumulate"));
    traps(&src, &[("low", "out of bounds"), ("high", "out of bounds"), ("add", "overflow")], "4\n");
}

#[test]
fn failed_entry_condition_traps_before_proved_loop() {
    let src = format!("{STENCIL}{}", r#"
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let xs = [4, 6]
    if mode == "short" { print(stencil(xs, 0, black_box(2))); return }
    if mode == "negative" { print(stencil(xs, black_box(-1), 1)); return }
    print(stencil(xs, 0, 1))
}
"#);
    proved(&src, "stencil");
    traps(&src, &[("short", "requires"), ("negative", "requires")], "1\n");
}

#[test]
fn counterexample_does_not_authorize_native_output() {
    for src in [stencil_app().replace("n < xs.len()", "n <= xs.len()"),
                stencil_app().replace("sum += 1", "sum += 2")] {
        let report = common::proof(&src, "stencil", false);
        assert!(report.contains("counterexample") && !report.contains("unsupported"), "{report}");
        let p = Project::new(&src);
        let out = p.cli("build", &["--release", "main.mg", "-o", "app"], 1);
        assert!(String::from_utf8_lossy(&out.stderr).contains("proof failed"), "{out:?}");
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn alias_shrink_invalidates_previously_true_bounds() {
    let src = r#"
fn shrink(xs: [i64]) { let discarded = xs.pop() }
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let mut xs = [17, 29]
    let alias = xs
    let i = black_box(1)
    if i >= 0 and i < xs.len() {
        if mode == "shrink" { shrink(alias) }
        print(xs[i])
    }
}
"#;
    traps(src, &[("shrink", "out of bounds")], "29\n");
}

#[test]
fn no_solver_never_silently_authorizes_elision() {
    for (src, contracted) in [(stencil_app(), true), (UNPROVED.to_owned(), false)] {
        let p = Project::new(&src);
        let out = run(p.magic("build")
            .env("MAGIC_Z3", p.0.join("absent-z3"))
            .args(["--release", "main.mg", "-o", "native"]), b"");
        if contracted {
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("proof failed"), "{out:?}");
            assert!(!p.0.join("native").exists());
        } else {
            assert!(out.status.success(), "{out:?}");
            let out = run(Command::new(p.0.join("native")).arg("add"), b"");
            assert_eq!(out.status.code(), Some(101), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("overflow"), "{out:?}");
        }
    }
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

#[test]
fn adjacent_stencil_matches_clang_and_rust() {
    let p = Project::new(&stencil_app());
    compiled(&p, true);
    let c = r#"
static int64_t xs[1000000];
int main(void) {
    for (int i = 0; i < 1000000; ++i) xs[i] = (i * 17) % 97;
    int64_t total = 0;
    begin();
    for (int r = 0; r < 32; ++r) {
#ifdef MAGIC
        total += mg_fn_stencil((mg_slice_i64){.data=xs, .len=1000000}, r, 999999);
#else
        for (int i = r; i < 999999; ++i) total += xs[i+1] > xs[i];
#endif
    }
    finish(total);
}
"#;
    let rust = r#"
fn main() {
    let xs: Vec<i64> = (0..1000000).map(|i| i * 17 % 97).collect();
    let mut total = 0i64;
    let start = std::env::var_os("MEASURE").map(|_| std::time::Instant::now());
    for r in 0..32 {
        total += xs[r..].windows(2).filter(|w| w[1] > w[0]).count() as i64;
    }
    let ns = start.map_or(0, |t| t.elapsed().as_nanos());
    println!("{total} {ns}");
}
"#;
    let rising = |n: i64| n - (17 * n) / 97;
    let expected = (0..32).map(|r| rising(999999) - rising(r)).sum();
    bench(&p, c, rust, expected);
}

