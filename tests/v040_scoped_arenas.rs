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

#[test]
fn legacy_initialized_alloc_and_slice_keep_their_meaning() {
    parity(r#"
fn main() needs { io } {
    arena {
        let mut a = arena.alloc(2, 5)
        let b = arena.slice(3, 8)
        a[0] = b[1]
        print(a[0], a[1], b.len())
    }
}
"#, "8 5 3\n");
}

#[test]
fn struct_handles_and_local_lists_share_storage_inside_the_region() {
    parity(r#"
struct Node { value: i64, next: i64 }
fn read(n: ArenaRef<Node>) -> i64 { return n.value }
fn main() needs { io } {
    let mut result = 0
    arena {
        let root: ArenaRef<Node> = arena.alloc(Node(value: 11, next: 1))
        let nodes: [ArenaRef<Node>] = arena.list(2)
        assert nodes.len() == 0
        let alias = nodes
        nodes.push(root)
        alias.push(arena.alloc(Node(value: 31, next: -1)))
        assert nodes.len() == 2
        let mut ids: [i64] = arena.list(3)
        ids.push(0)
        ids.extend([1, 2])
        ids[1] = 4
        assert ids.pop() == Some(2)
        ids.push(9)
        assert ids.len() == 3 and ids[1] == 4 and ids[2] == 9
        arena {
            let more: [ArenaRef<Node>] = arena.list(1)
            more.push(root)
            result = read(more[0]) + nodes[root.next].value
        }
        assert root.value == 11
    }
    print(result)
}
"#, "42\n");
}

#[test]
fn early_exits_restore_marks_and_scalar_snapshots_survive() {
    parity(r#"
struct Row { key: i64 }
fn read(x: Option<i64>) -> Option<i64> {
    arena {
        let v: [i64] = arena.list(8192)
        let r = arena.alloc(Row(key: 41))
        v.push(r.key)
        let n = x?
        return Some(v[0] + n)
    }
}
fn main() needs { io } {
    let mut sum = 0
    for i in 0..100 {
        arena {
            let scratch: [i64] = arena.list(8192)
            scratch.push(i)
            if i == 99 { break }
            if i % 2 == 0 { continue }
            sum += scratch[0]
        }
    }
    for j in 0..100 {
        assert read(None) == None
        assert read(Some(1)) == Some(42)
    }
    print(sum)
}
"#, "2401\n");
}

#[test]
fn capacity_is_hard_for_alias_push_extend_and_excessive_sizes() {
    traps(r#"
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    arena {
        let zero: [i64] = arena.list(0)
        assert zero.len() == 0
        let xs: [i64] = arena.list(2)
        let alias = xs
        xs.push(8)
        if mode == "negative" { let bad: [i64] = arena.list(black_box(-1)); print(bad.len()) }
        if mode == "huge" { let bad: [i64] = arena.list(black_box(9223372036854775807)); print(bad.len()) }
        if mode == "zero" { zero.push(1) }
        if mode == "extend" { alias.extend([1, 2]) }
        if mode == "index" { print(xs[1]) }
        alias.push(9)
        if mode == "push" { xs.push(10) }
        print(xs.len(), xs[1])
    }
}
"#, &[("zero", "arena list capacity"), ("push", "arena list capacity"), ("extend", "arena list capacity"),
       ("negative", "arena list capacity"), ("huge", "arena out of memory"), ("index", "out of bounds")], "2 9\n");
}

const TYPES: &str = r#"
struct Cell { n: i64 }
struct Holder { cell: Option<ArenaRef<Cell>> }
"#;

fn escape(body: &str) {
    let src = format!("{TYPES}\n{body}");
    let report = common::check(&src, 1);
    let diag = report.split("\"code\":\"arena_escape\"").nth(1)
        .unwrap_or_else(|| panic!("{src}\n{report}"));
    let diag = diag.split("},{").next().unwrap();
    assert!(diag.contains("\"line\":") && diag.contains("\"message\":\"") && diag.contains("arena")
        && diag.contains("\"hint\":\""), "{src}\n{report}");
    assert!(!report.contains("\"code\":\"type_mismatch\"") && !report.contains("\"code\":\"unknown_method\""),
        "{src}\n{report}");
}

#[test]
fn requires_lexical_arena_and_drop_free_payloads() {
    for src in [
        "fn bad() { let xs: [i64] = arena.list(3) }",
        "struct Cell { n: i64 } fn bad() { let x = arena.alloc(Cell(n: 4)) }",
    ] {
        common::rejects(src, "arena_required");
    }
    for src in [
        "fn bad() { arena { let xs: [str] = arena.list(3) } }",
        "struct Row { s: str } fn bad() { arena { let x = arena.alloc(Row(s: \"x\")) } }",
        "fn bad() { arena { let x = arena.alloc(42) } }",
    ] {
        common::rejects(src, "arena_payload");
    }
}

#[test]
fn no_direct_wrapped_return_or_try_escape() {
    for src in [
        "fn bad() -> ArenaRef<Cell> { arena { return arena.alloc(Cell(n: 1)) } }",
        "fn bad() -> [i64] { arena { let xs: [i64] = arena.list(2); return xs } }",
        "fn bad() -> Holder { arena { let x = arena.alloc(Cell(n: 1)); return Holder(cell: Some(x)) } }",
        "fn bad() -> Result<i64, ArenaRef<Cell>> { arena { let e: Result<i64, ArenaRef<Cell>> = Err(arena.alloc(Cell(n: 1))); let n = e?; return Ok(n) } }",
    ] { escape(src); }
}

#[test]
fn no_outer_local_field_list_or_nested_region_escape() {
    for src in [
        "fn bad() { let mut x: Option<ArenaRef<Cell>> = None; arena { x = Some(arena.alloc(Cell(n: 1))) } }",
        "fn bad() { let mut h = Holder(cell: None); arena { h.cell = Some(arena.alloc(Cell(n: 1))) } }",
        "fn bad() { let rows: [ArenaRef<Cell>] = []; arena { rows.push(arena.alloc(Cell(n: 1))) } }",
        "fn bad() { let mut dst = [0]; arena { let xs: [i64] = arena.list(2); dst = xs } }",
        "fn bad() { arena { let rows: [ArenaRef<Cell>] = arena.list(2); arena { rows.push(arena.alloc(Cell(n: 1))) } } }",
    ] { escape(src); }
}

#[test]
fn no_indirect_escape_via_alias_and_transitive_helper() {
    escape(r#"
fn save(rows: [ArenaRef<Cell>], x: ArenaRef<Cell>) { rows.push(x) }
fn forward(rows: [ArenaRef<Cell>], x: ArenaRef<Cell>) { save(rows, x) }
fn bad() {
    let rows: [ArenaRef<Cell>] = []
    arena {
        let alias = rows
        forward(alias, arena.alloc(Cell(n: 4)))
    }
}
"#);
    escape(r#"
fn save(rows: [[i64]], row: [i64]) { rows.push(row) }
fn bad() {
    let rows: [[i64]] = []
    arena {
        let xs: [i64] = arena.list(1)
        save(rows, xs)
    }
}
"#);
}

#[test]
fn no_publication_to_channels_mutex_or_scoped_tasks() {
    for src in [
        "fn bad() needs { async } { let ch: chan<ArenaRef<Cell>> = chan(1); arena { send(ch, arena.alloc(Cell(n: 1))) } }",
        "fn bad() { arena { let mu = Mutex.new(arena.alloc(Cell(n: 1))) } }",
        "fn bad() { let mu = Mutex.new(Holder(cell: None)); arena { let x = arena.alloc(Cell(n: 1)); lock mu as mut h { h.cell = Some(x) } } }",
        "fn bad() needs { par } { arena { let x = arena.alloc(Cell(n: 1)); let ys = parallel_map([1], |i| i + x.n) } }",
        "fn worker(x: ArenaRef<Cell>) {} fn bad() needs { async } { arena { let x = arena.alloc(Cell(n: 1)); scope { spawn worker(x) } } }",
        "fn worker(xs: [i64]) {} fn bad() needs { async } { arena { let xs: [i64] = arena.list(2); scope { spawn worker(xs) } } }",
    ] { escape(src); }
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

const TREE: &str = r#"
struct Node { value: i64, left: i64, right: i64 }
fn visit(nodes: [ArenaRef<Node>], index: i64) -> i64 {
    let item = nodes[index]
    if item.left >= nodes.len() { return item.value }
    return item.value + visit(nodes, item.left) + visit(nodes, item.right)
}
fn trees(rounds: i64, n: i64) -> i64 {
    let mut total = 0
    for round in 0..rounds {
        arena {
            let nodes: [ArenaRef<Node>] = arena.list(n)
            for i in 0..n {
                let node = arena.alloc(Node(value: i + round, left: 2 * i + 1, right: 2 * i + 2))
                nodes.push(node)
            }
            total += visit(nodes, 0)
        }
    }
    return total
}
fn main() needs { io } { print(trees(black_box(100), black_box(32767))) }
"#;

fn expected() -> i64 {
    100 * 32767 * 32766 / 2 + 32767 * 99 * 100 / 2
}

#[test]
fn hundred_rounds_have_one_constant_work_reset_per_tree_and_no_heap() {
    let p = Project::new(TREE);
    let c = compiled(&p, true);
    let marker = "void mg_arena_restore(mg_arena_mark *mark) {";
    assert_eq!(c.matches(marker).count(), 1);
    let restore = c.split_once(marker).unwrap().1.split("\n}").next().unwrap();
    let restore = restore.replace("while (mg_growth != mark->growth)", "");
    for loop_token in ["while", "for (", "for(", "goto ", "mg_arena_restore("] {
        assert!(!restore.contains(loop_token), "unexpected reset traversal: {restore}");
    }
    let probe = r#"
    if (mg_growth != mark->growth || mark->pos != 0) abort();
    if (mg_arena_pos < 32767u * 24u || mg_arena_pos > 4u * 1024u * 1024u) abort();
    if (resets && peak != mg_arena_pos) abort();
    peak = mg_arena_pos;
    ++resets;
"#;
    let c = c.replace(marker, &format!("{marker}\n{probe}"));
    let source = format!("static unsigned resets, peak;\n{c}");
    instrument(&p, &source);
    p.write("audit.c", r#"
#define main magic_program_main
#include "emitted.c"
#undef main
int main(void) {
    long long answer = mg_fn_trees(100, 32767);
    if (resets != 100 || mg_arena_pos || mg_growth || heap_calls) abort();
    printf("%lld\n", answer);
}
"#);
    let out = run(Command::new("clang").current_dir(&p.0)
        .args(["-std=c11", "-O3", "audit.c", "-lm", "-o", "audit"]), b"");
    assert!(out.status.success(), "{out:?}");
    exact(Engine::Release, &run(&mut Command::new(p.0.join("audit")), b""), 0, &format!("{}\n", expected()), "");
}

#[test]
fn arena_tree_is_clean_under_address_and_leak_sanitizers() {
    let p = Project::new(TREE);
    let out = run(p.magic("build")
        .env("MAGIC_CC_SINGLE_TU","1")
        .env("MAGIC_CC_FLAGS","-fsanitize=address,leak -fno-omit-frame-pointer")
        .args(["--release", "main.mg", "-o", "sanitized"]), b"");
    assert!(out.status.success(), "{out:?}");
    let binary = fs::read(p.0.join("sanitized")).unwrap();
    assert!(binary.windows(11).any(|w| w == b"__asan_init"));
    let out = run(Command::new(p.0.join("sanitized"))
        .env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
        .env("LSAN_OPTIONS", "exitcode=23"), b"");
    exact(Engine::Release, &out, 0, &format!("{}\n", expected()), "");
}

#[test]
fn tree_build_and_walk_match_clang_arena_and_safe_rust() {
    let p = Project::new(TREE);
    compiled(&p, true);
    let c = r#"
enum { N = 32767 };
#ifndef MAGIC
typedef struct { int64_t value, left, right; } Node;
static Node arena[N];
static Node *refs[N];
static size_t cursor;
static Node *alloc_node(Node x) {
    if (cursor >= N) abort();
    arena[cursor] = x;
    return &arena[cursor++];
}
static int64_t visit(int64_t i) {
    Node *x = refs[i];
    if (x->left >= N) return x->value;
    return x->value + visit(x->left) + visit(x->right);
}
#endif
int main(void) {
    begin();
#ifdef MAGIC
    int64_t sum = mg_fn_trees(100, N);
#else
    int64_t sum = 0;
    for (int r = 0; r < 100; ++r) {
        for (int i = 0; i < N; ++i) refs[i] = alloc_node((Node){i+r, 2*i+1, 2*i+2});
        sum += visit(0);
        cursor = 0;
    }
#endif
    finish(sum);
}
"#;
    let rust = r#"
struct Node { value: i64, left: usize, right: usize }
fn visit(nodes: &[Node], refs: &[usize], i: usize) -> i64 {
    let x = &nodes[refs[i]];
    if x.left >= refs.len() { return x.value; }
    x.value + visit(nodes, refs, x.left) + visit(nodes, refs, x.right)
}
fn main() {
    let mut arena = Vec::with_capacity(32767);
    let mut refs = Vec::with_capacity(32767);
    let mut sum = 0;
    let start = std::env::var_os("MEASURE").map(|_| std::time::Instant::now());
    for r in 0..100 {
        for i in 0..32767 {
            refs.push(arena.len());
            arena.push(Node { value: (i+r) as i64, left: 2*i+1, right: 2*i+2 });
        }
        sum += visit(&arena, &refs, 0);
        arena.clear();
        refs.clear();
    }
    let ns = start.map_or(0, |t| t.elapsed().as_nanos());
    println!("{sum} {ns}");
}
"#;
    bench(&p, c, rust, expected());
}

