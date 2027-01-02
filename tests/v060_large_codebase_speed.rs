pub mod common;
use common::Project;
use magic_compiler::{
    ast::*,
    check::{self, Diagnostic},
    lexer,
    parser::Parser,
};
use std::collections::HashMap;
use std::time::Instant;
use std::{
    collections::BTreeSet,
    env, fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

#[path = "../src/check/alias.rs"]
mod alias;

struct TypeInfo {
    inner: check::TypeInfo,
    source_labels: HashMap<String, String>,
}

impl std::ops::Deref for TypeInfo {
    type Target = check::TypeInfo;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

fn err(
    diags: &mut Vec<Diagnostic>,
    code: &'static str,
    line: usize,
    func: &str,
    msg: impl Into<String>,
) {
    let message = msg.into();
    let hint = check::diagnostic_hint(code, &message);
    diags.push(Diagnostic {
        code,
        line,
        func: func.into(),
        message,
        hint,
    });
}

fn root_var_name(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Var(n) => Some(n),
        ExprKind::Field(b, _) | ExprKind::Index(b, _) => root_var_name(b),
        _ => None,
    }
}

fn indexed_storage(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Index(..) => true,
        ExprKind::Field(base, _) => indexed_storage(base),
        _ => false,
    }
}

fn parse(src: &str) -> (Program, usize) {
    let mut p = Parser::new(lexer::lex(src).unwrap())
        .parse_program()
        .unwrap();
    let n = assign_expr_ids(&mut p);
    (p, n)
}

fn diamond(depth: usize) -> String {
    let mut src = String::from("struct D0 { val: i64 }\n");
    for i in 1..=depth {
        let j = i - 1;
        src.push_str(&format!("struct D{i} {{ left: D{j}, right: D{j} }}\n"));
    }
    src
}

fn checked(src: &str) -> (Vec<Diagnostic>, check::TypeInfo, Program) {
    let (p, n) = parse(src);
    check::check_program(&p, n)
}

fn exact(ds: &[Diagnostic], expected: &[(&str, usize, &str, &str)]) {
    let actual: Vec<_> = ds
        .iter()
        .map(|d| (d.code, d.line, d.func.as_str(), d.message.as_str()))
        .collect();
    assert_eq!(actual, expected);
    for d in ds {
        let hint = match d.code {
            "readonly_mutation" => {
                "take an independent copy (use `.to_owned()` for views), or change the parameter to allow writes"
            }
            "readonly_escape" => {
                "return or store only owned data with no shared children from the readonly argument"
            }
            "noalias_overlap" => {
                "pass separate allocations or remove the exclusive qualifier from the API"
            }
            "unused_need" => {
                "remove the unused capability from the function's `needs { ... }` clause"
            }
            "type_mismatch" => {
                "Magic has no implicit numeric coercion; use an explicit cast like `i32(x)`, `i64(x)`, or `f64(x)`, or align the expected type"
            }
            "unbound_name" => "check spelling, declare with `let`, or add `import <module>`",
            "linear_in_collection" => {
                "keep linear values in local variables, tuples, Option/Result, or structs instead of heap collections"
            }
            "chan_shared_mut" => {
                "send immutable values, lists, maps, or structs without Pool<T> or StrBuf over channels"
            }
            "arena_payload" => {
                "store a concrete drop-free struct of fixed-width fields, bool, SIMD vectors, masks, or arena handles in the arena"
            }
            "arena_escape" => {
                "keep arena data inside its `arena { ... }` block; copy scalars out or use `Pool<T>` for persistent state"
            }
            "spawn_shared_mut" => {
                "pass immutable values, a Channel<T>, or a Mutex<T> instead of shared mutable collections"
            }
            _ => panic!("{d:?}"),
        };
        assert_eq!(d.hint.as_deref(), Some(hint));
    }
}

fn functions(p: &Program) -> Vec<&str> {
    p.funcs.iter().map(|f| f.name.as_str()).collect()
}

#[test]
fn committed_inference_has_one_specialization() {
    use Type::*;
    let (ds, ti, p) = checked(
        r#"struct Parcel<T> { item: T }
fn id<T>(x: T) -> T { return x }
fn work(x: i32) -> i32 needs { io } {
    let a = [1, id(x)]
    let b = {"k": id(x)}
    let c = Parcel(item: id(x))
    let d = a.map(|v| id(v))
    return c.item
}"#,
    );
    exact(&ds, &[]);
    exact(
        &ti.warnings,
        &[(
            "unused_need",
            3,
            "work",
            "function 'work' declares unused capability 'io'",
        )],
    );
    let parcel = Struct("__mgI06_Parcel1_3_i32".into());
    let id = "__mgI02_id1_3_i32";
    let xs = List(Box::new(I32));
    assert_eq!(
        ti.expr_types,
        vec![
            Unknown,
            xs.clone(),
            I32,
            I32,
            I32,
            Map(Box::new(Str), Box::new(I32)),
            Str,
            I32,
            I32,
            parcel.clone(),
            I32,
            I32,
            xs.clone(),
            xs,
            I32,
            I32,
            I32,
            I32,
            parcel,
            I32
        ]
    );
    assert_eq!(
        ti.call_targets,
        HashMap::from([3, 7, 10, 15].map(|i| (i, id.into())))
    );
    assert_eq!(
        ti.struct_targets,
        HashMap::from([(9, "__mgI06_Parcel1_3_i32".into())])
    );
    assert_eq!(functions(&p), ["work", id]);
    assert_eq!(p.structs.len(), 1);
    assert_eq!(p.structs[0].fields[0].ty, I32);
}

#[test]
fn rejected_lambda_discards_the_entire_speculation() {
    let (ds, ti, p) = checked(
        r#"effect Clock { fn now() -> i64 }
fn hidden<T>(x: T) -> T needs { io } { return x }
fn bad() needs { io } {
    let f = |v| hidden(true)
}"#,
    );
    exact(
        &ds,
        &[(
            "type_mismatch",
            4,
            "bad",
            "lambda can only be passed to `map`, `filter`, `any`, or `parallel_map`",
        )],
    );
    exact(
        &ti.warnings,
        &[(
            "unused_need",
            3,
            "bad",
            "function 'bad' declares unused capability 'io'",
        )],
    );
    assert_eq!(ti.expr_types, vec![Type::Unknown; 4]);
    assert!(
        ti.call_targets.is_empty() && ti.struct_targets.is_empty() && ti.method_targets.is_empty()
    );
    assert_eq!(functions(&p), ["bad"]);
}

#[test]
fn failed_literal_probe_keeps_only_committed_errors_and_targets() {
    use Type::*;
    let (ds, ti, p) = checked(
        r#"fn id<T>(x: T) -> T { return x }
fn bad(x: i32) {
    let a = [missing(), id(x), true]
    let b = {"k": id(x), "b": false}
}"#,
    );
    exact(
        &ds,
        &[
            ("unbound_name", 3, "bad", "unknown function `missing`"),
            (
                "type_mismatch",
                3,
                "bad",
                "cannot infer concrete type arguments for `id`",
            ),
            (
                "type_mismatch",
                4,
                "bad",
                "map value type mismatch: expected i32, got bool",
            ),
        ],
    );
    exact(&ti.warnings, &[]);
    assert_eq!(
        ti.expr_types,
        vec![
            Unknown,
            List(Box::new(Error)),
            Error,
            I64,
            Unknown,
            Bool,
            Map(Box::new(Str), Box::new(I32)),
            Str,
            I32,
            I32,
            Str,
            Bool,
            I32
        ]
    );
    assert_eq!(
        ti.call_targets,
        HashMap::from([(8, "__mgI02_id1_3_i32".into())])
    );
    assert_eq!(functions(&p), ["bad", "__mgI02_id1_3_i32"]);
}

const WRITE: &str = "cannot change storage borrowed through a readonly parameter";

#[test]
fn depth_twenty_type_properties() {
    let src = diamond(20)
        + r#"linear struct Token { id: i64 }
enum Choice { Empty, SomeToken(Token) }
struct Bag { base: D20, item: Choice }
struct Wire { base: D20, buf: StrBuf }
struct Group { base: D20, xs: [i64] }
fn linear_bad(xs: [Bag]) {}
fn chan_bad(xs: chan<Wire>) {}
fn escape(x: D20) -> ArenaRef<D20> { arena { return arena.alloc(x) } }
fn write_bad(readonly x: Group) { x.xs.push(1) }
fn task(x: Group) {}
fn launch(x: Group) needs { async } { scope { spawn task(x) } }
fn valid(xs: [D20], ch: chan<D20>) {}
fn reject(x: Wire) { arena { let a = arena.alloc(x) } }
"#;
    let (p, count) = parse(&src);
    let t = Instant::now();
    let (ds, ti, _) = check::check_program(&p, count);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    eprintln!("depth=20 check_ms={ms:.3}");
    exact(
        &ds,
        &[
            (
                "linear_in_collection",
                27,
                "linear_bad",
                "cannot store linear type Bag in list `[Bag]`",
            ),
            (
                "chan_shared_mut",
                28,
                "chan_bad",
                "cannot send `Wire` (contains Pool or StrBuf) over a channel",
            ),
            (
                "arena_escape",
                29,
                "escape",
                "cannot return arena-allocated value outside its `arena` block",
            ),
            (
                "spawn_shared_mut",
                32,
                "launch",
                "cannot pass `Group` (shared mutable collection or `mut` parameter) to `spawn`ed `task`",
            ),
            (
                "arena_payload",
                34,
                "reject",
                "`arena.alloc(value)` requires a concrete drop-free struct, got Wire",
            ),
            ("readonly_mutation", 30, "write_bad", WRITE),
        ],
    );
    exact(&ti.warnings, &[]);
    if strict() {
        assert!(ms <= 50.0, "depth 20 took {ms:.3} ms");
    }
}

#[test]
fn alias_diagnostics_follow_source_and_fixed_point_order() {
    let mut src = String::from(
        r#"struct Batch { rows: [[i64]] }
fn odd(xs: [i64], n: i64) { if n > 0 { even(xs, n-1) } }
fn even(xs: [i64], n: i64) { if n > 0 { odd(xs, n-1) } else { xs.push(1) } }
fn rec(readonly xs: [i64]) { odd(xs, 6) }
fn pair(noalias readonly a: [i64], readonly b: [i64]) {}
fn overlap(xs: [i64]) { pair(xs, xs) }
fn loops(readonly xs: [i64], n: i64) {
    let mut a = [0]
    let mut b = [1]
    for i in 0..n { a = b; b = xs; continue }
    a.push(2)
}
fn stash(rows: [[i64]], xs: [i64]) { rows.push(xs) }
fn indirect(readonly xs: [i64]) { let rows: [[i64]] = []; stash(rows, xs); rows[0].push(1) }
fn deep(readonly data: Batch) { data.rows[0].push(3) }
fn safe(readonly data: Batch) { let a = data.rows[0].copy(); a.push(3); pair(a, a.copy()) }
fn distant(readonly xs: [i64]) { chain0(xs) }
"#,
    );
    let mut mutated = HashMap::new();
    for name in [
        "odd", "even", "rec", "loops", "stash", "indirect", "deep", "distant",
    ] {
        mutated.insert(name.to_string(), std::collections::HashSet::from([0]));
    }
    for i in 0..32 {
        let target = if i == 31 {
            "xs.push(3)".to_owned()
        } else {
            format!("chain{}(xs)", i + 1)
        };
        src.push_str(&format!("fn chain{i}(xs: [i64]) {{ {target} }}\n"));
        mutated.insert(format!("chain{i}"), std::collections::HashSet::from([0]));
    }
    for _ in 0..6 {
        let (ds, ti, _) = checked(&src);
        exact(
            &ds,
            &[
                ("readonly_mutation", 4, "rec", WRITE),
                (
                    "noalias_overlap",
                    6,
                    "overlap",
                    "pass disjoint storage to `a` and the other arguments of `pair`",
                ),
                ("readonly_mutation", 11, "loops", WRITE),
                (
                    "readonly_escape",
                    14,
                    "indirect",
                    "readonly storage cannot escape through a return or into caller-reachable state",
                ),
                ("readonly_mutation", 14, "indirect", WRITE),
                ("readonly_mutation", 15, "deep", WRITE),
                ("readonly_mutation", 17, "distant", WRITE),
            ],
        );
        exact(&ti.warnings, &[]);
        assert_eq!(ti.arg_mutations, mutated);
    }
}

fn strict() -> bool {
    std::env::var("MAGIC_BENCH_STRICT").as_deref() == Ok("1")
}

#[test]
fn fresh_paths_and_parameter_edges_stay_distinct() {
    let mut src = String::from(
        r#"fn make() -> [i64] { return [1] }
fn pair(noalias readonly a: [i64], readonly b: [i64]) {}
fn put(rows: [[i64]], item: [i64]) { rows.push(item) }
fn exercise(rows: [[i64]], readonly xs: [i64], k: i64) {
    let mut a = make()
    let mut b = make()
    for i in 0..k {
        if i == 2 { a = make(); continue }
        b = make()
        if i == 5 { break }
    }
    pair(a, b)
"#,
    );
    for i in 0..48 {
        src.push_str(&format!(
            "    let r{i}: [[i64]] = []; put(r{i}, make()); r{i}[0].push(k)\n"
        ));
    }
    src.push_str("    put(rows, xs)\n    rows[0].push(5)\n}\n");
    let (ds, ti, _) = checked(&src);
    exact(
        &ds,
        &[
            (
                "readonly_escape",
                61,
                "exercise",
                "readonly storage cannot escape through a return or into caller-reachable state",
            ),
            ("readonly_mutation", 62, "exercise", WRITE),
        ],
    );
    assert_eq!(
        ti.arg_mutations["exercise"],
        std::collections::HashSet::from([0, 1])
    );
}

fn workload(n: usize, mixed: bool) -> String {
    let mut src = if mixed { diamond(8) } else { String::new() };
    for i in 0..n {
        let tail = i % 16 == 15 || i + 1 == n;
        let extra = if mixed { ", tree: D8" } else { "" };
        src.push_str(&format!("fn step{i}(xs: [i64], k: i64{extra}) {{\n"));
        if mixed {
            src.push_str(
                r#"let a = [k, 1, 2]
let b = {"x": k, "y": 3}
let c = [a[0], k]
let d = {k: c[1], 4: a[2]}
"#,
            );
        } else {
            src.push_str("let mut dst: [i64] = [k]\nfor j in 0..k { if j > 1 { dst = xs.copy(); continue }; dst.push(j) }\n");
        }
        if tail {
            src.push_str("xs.push(k)\n");
        } else {
            let arg = if mixed { ", tree" } else { "" };
            src.push_str(&format!("step{}(xs, k{arg})\n", i + 1));
        }
        src.push_str("}\n");
    }
    src
}

fn samples(n: usize, mixed: bool) -> (f64, f64) {
    let (p, count) = parse(&workload(n, mixed));
    let t = Instant::now();
    let (errors, inner, cp) = check::check_program(&p, count);
    let check_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert!(errors.is_empty(), "{:?}", &errors[..errors.len().min(3)]);
    exact(&inner.warnings, &[]);
    assert_eq!(inner.arg_mutations.len(), n);
    for i in 0..n {
        assert_eq!(
            inner.arg_mutations[&format!("step{i}")],
            std::collections::HashSet::from([0])
        );
    }
    let mut ti = TypeInfo {
        inner,
        source_labels: HashMap::new(),
    };
    let expected = std::mem::take(&mut ti.inner.arg_mutations);
    let mut diags = Vec::new();
    let start = Instant::now();
    let summary = alias::check_mut_aliases(&cp, &ti, &mut diags);
    let alias_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(summary, expected);
    assert!(diags.is_empty(), "{diags:?}");
    eprintln!(
        "mixed={mixed} n={n} expressions={count} check_ms={check_ms:.3} alias_ms={alias_ms:.3}"
    );
    (check_ms, alias_ms)
}

fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[xs.len() / 2]
}

fn scaling(mixed: bool) {
    let mut small = Vec::new();
    let mut large = Vec::new();
    for _ in 0..if strict() { 3 } else { 1 } {
        small.push(samples(200, mixed));
        large.push(samples(400, mixed));
    }
    let measurements = |v: &[(f64, f64)]| {
        (
            median(v.iter().map(|x| x.0).collect()),
            median(v.iter().map(|x| x.1).collect()),
        )
    };
    let (c1, a1) = measurements(&small);
    let (c2, a2) = measurements(&large);
    eprintln!("median mixed={mixed} check_ms={c1:.3}->{c2:.3} alias_ms={a1:.3}->{a2:.3}");
    if strict() {
        let target = if mixed { 250.0 } else { 10.0 };
        let observed = if mixed { c2 } else { a2 };
        assert!(
            observed <= target,
            "mixed={mixed} took {observed:.3} ms, budget {target} ms"
        );
        if mixed {
            assert!(a2 <= 20.0, "mixed alias pass took {a2:.3} ms");
        }
        assert!(c2 <= 2.8 * c1 + 2.0, "check scaling {c1:.3} -> {c2:.3}");
        assert!(a2 <= 2.8 * a1 + 1.0, "alias scaling {a1:.3} -> {a2:.3}");
    }
}

#[test]
fn literals_diamond_and_calls_scale() {
    scaling(true);
}

#[test]
fn loop_and_call_graph_aliases_scale() {
    scaling(false);
}

fn native_project(total: usize) -> Project {
    let mut main = String::from(
        r#"import mathlib as lib
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    if mode == "overflow" { print(lib.plus(black_box(9223372036854775807))); return }
    if mode == "bounds" { print(lib.read([7], black_box(3))); return }
    let mut x = black_box(0)
"#,
    );
    let mut lib = String::from(
        "fn plus(x: i64) -> i64 {\n    return x + 1\n}\nfn read(xs: [i64], i: i64) -> i64 {\n    return xs[i]\n}\n",
    );
    for i in 0..total - 3 {
        main.push_str(&format!("    x = lib.add{i}(x)\n"));
        lib.push_str(&format!("fn add{i}(x: i64) -> i64 {{ return x + 1 }}\n"));
    }
    main.push_str("    print(x)\n}\n");
    let p = Project::new(&main);
    p.write("mathlib.mg", &lib);
    p.write(
        "clang",
        r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$TRACE"
PATH="$ORIGINAL_PATH"
export PATH
clang "$@"
printf 'done\n' >> "$TRACE"
"#,
    );
    fs::set_permissions(p.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();
    p
}

struct Build {
    ms: f64,
    clang_ms: f64,
    whole: usize,
    overlap: usize,
    units: Vec<String>,
    linked: BTreeSet<String>,
    runs: Vec<Output>,
}

fn build(p: &Project, mode: &str, single: bool, want: usize) -> Build {
    p.write("trace", "");
    let path = env::var_os("PATH").unwrap();
    let wrapped =
        env::join_paths(std::iter::once(p.0.clone()).chain(env::split_paths(&path))).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
    cmd.current_dir(&p.0)
        .args(["build", mode, "main.mg", "-o", "app"])
        .env("ORIGINAL_PATH", path)
        .env("PATH", wrapped)
        .env("TRACE", p.0.join("trace"))
        .env(
            "XDG_CACHE_HOME",
            p.0.join(if single { "reference" } else { "cache" }),
        )
        .env("MAGIC_CC_SINGLE_TU", if single { "1" } else { "0" })
        .env("MAGIC_CC_ARCH", "none");
    for key in [
        "MAGIC_CC_LTO",
        "MAGIC_NO_CACHE",
        "MAGIC_CC_FLAGS",
        "MAGIC_CC_SHARDS",
    ] {
        cmd.env_remove(key);
    }
    let app = p.0.join("app");
    if app.exists() {
        fs::remove_file(&app).unwrap();
    }
    let start = Instant::now();
    let output = cmd.output().unwrap();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    assert!(output.status.success(), "{output:?}");
    let report = String::from_utf8(output.stdout).unwrap();
    let clang_ms: f64 = report
        .split("clang=")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut whole = 0;
    let mut overlap = 0;
    let mut active = 0usize;
    let trace = fs::read_to_string(p.0.join("trace")).unwrap();
    let mut units = Vec::new();
    let mut linked = BTreeSet::new();
    for line in trace.lines() {
        if line == "done" {
            active -= 1;
            continue;
        }
        active += 1;
        overlap = overlap.max(active);
        let args: Vec<_> = line.split_whitespace().collect();
        if args.contains(&"-c") {
            let src = args.iter().find(|s| s.ends_with(".c")).unwrap();
            units.push(src.rsplit('/').next().unwrap().to_owned());
            assert!(
                args.contains(&if mode == "--dev" { "-O0" } else { "-O3" }),
                "{line}"
            );
        } else {
            if args.iter().any(|a| a.ends_with(".c")) {
                whole += 1;
            }
            linked.extend(
                args.iter()
                    .filter(|a| a.ends_with(".o"))
                    .map(|a| a.to_string()),
            );
        }
    }
    units.sort();
    eprintln!(
        "{mode} single={single} want={want} ms={ms:.3} clang_ms={clang_ms:.3} whole={whole} overlap={overlap} compiled={units:?} linked={}",
        linked.len()
    );
    let runs: Vec<_> = ["ok", "overflow", "bounds"]
        .iter()
        .map(|arg| {
            Command::new(&app)
                .arg(arg)
                .current_dir(&p.0)
                .output()
                .unwrap()
        })
        .collect();
    assert_eq!(runs[0].status.code(), Some(0), "{runs:?}");
    assert_eq!(runs[0].stdout, format!("{want}\n").as_bytes());
    assert!(runs[0].stderr.is_empty());
    for (i, msg) in [
        (1, "mathlib.mg:2: integer overflow"),
        (2, "mathlib.mg:5: index 3 out of bounds (len 1)"),
    ] {
        assert_eq!(runs[i].status.code(), Some(101), "{runs:?}");
        assert!(runs[i].stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&runs[i].stderr).contains(msg),
            "{runs:?}"
        );
    }
    Build {
        ms,
        clang_ms,
        whole,
        overlap,
        units,
        linked,
        runs,
    }
}

fn same_runs(a: &Build, b: &Build) {
    for (x, y) in a.runs.iter().zip(&b.runs) {
        assert_eq!(
            (x.status, &x.stdout, &x.stderr),
            (y.status, &y.stdout, &y.stderr)
        );
    }
}

fn shards(b: &Build) -> usize {
    b.units.iter().filter(|s| s.starts_with("shard_")).count()
}

fn edit_measurement(mode: &str) -> (Build, Build, Build) {
    let p = native_project(99);
    let cold = build(&p, mode, false, 96);
    let reference = build(&p, mode, true, 96);
    same_runs(&cold, &reference);
    let old = fs::read_to_string(p.0.join("mathlib.mg")).unwrap();
    let new = old.replace(
        "fn add17(x: i64) -> i64 { return x + 1 }",
        "fn add17(x: i64) -> i64 { return x + 8 }",
    );
    assert_ne!(old, new);
    p.write("mathlib.mg", &new);
    let edit = build(&p, mode, false, 103);
    let edited_reference = build(&p, mode, true, 103);
    same_runs(&edit, &edited_reference);
    let warm = build(&p, mode, false, 103);
    same_runs(&edit, &warm);
    assert!(reference.units.is_empty() && edited_reference.units.is_empty());
    assert_eq!((reference.whole, edited_reference.whole), (1, 1));
    assert!(warm.units.is_empty() && warm.linked.is_empty() && warm.whole == 0);
    (cold, edit, warm)
}

fn verify_edit(cold: &Build, edit: &Build) {
    assert!(
        shards(cold) >= 2,
        "expected sharded compilation, saw {:?}",
        cold.units
    );
    assert_eq!(cold.whole + edit.whole, 0);
    assert_eq!(edit.units.len(), 1);
    assert_eq!(shards(edit), 1);
    assert!(cold.units.contains(&edit.units[0]));
    assert_eq!(cold.linked.len(), cold.units.len());
    assert_eq!(cold.linked.difference(&edit.linked).count(), 1);
    assert_eq!(edit.linked.difference(&cold.linked).count(), 1);
}

#[test]
fn release_edit_uses_one_shard() {
    let (cold, edit, _) = edit_measurement("--release");
    verify_edit(&cold, &edit);
}

#[test]
fn dev_edit_uses_one_shard() {
    let runs: Vec<_> = (0..if strict() { 3 } else { 1 })
        .map(|_| edit_measurement("--dev"))
        .collect();
    let timing = |f: fn(&(Build, Build, Build)) -> f64| median(runs.iter().map(f).collect());
    let cold = timing(|r| r.0.ms);
    let edit = timing(|r| r.1.ms);
    let warm = timing(|r| r.2.ms);
    let cold_cc = timing(|r| r.0.clang_ms);
    let edit_cc = timing(|r| r.1.clang_ms);
    eprintln!(
        "median dev cold={cold:.3} edit={edit:.3} warm={warm:.3} cold_clang={cold_cc:.3} edit_clang={edit_cc:.3}"
    );
    for (c, e, _) in &runs {
        verify_edit(c, e);
    }
    if strict() {
        assert!(
            edit < cold && edit_cc < cold_cc,
            "dev build did not improve after edit"
        );
    }
}

#[test]
fn native_threshold_and_cap() {
    let mut observed = Vec::new();
    let mut expected = Vec::new();
    for n in [47, 48, 576] {
        let p = native_project(n);
        let b = build(&p, "--dev", false, n - 3);
        let r = build(&p, "--release", false, n - 3);
        same_runs(&b, &r);
        let avail = std::thread::available_parallelism().unwrap().get();
        let want = if n < 48 {
            0
        } else {
            (n / 24).min(avail).clamp(2, 24)
        };
        observed.push((n, shards(&b), shards(&r)));
        expected.push((n, want, want));
        if strict() && n == 576 && avail > 1 && shards(&b) > 0 {
            assert!(b.overlap > 1 && r.overlap > 1);
        }
    }
    assert_eq!(observed, expected);
}

#[test]
fn dev_signature_change_invalidates_header_users() {
    let p = native_project(99);
    let before = build(&p, "--dev", false, 96);
    let lib = fs::read_to_string(p.0.join("mathlib.mg")).unwrap();
    p.write(
        "mathlib.mg",
        &lib.replace(
            "fn add17(x: i64) -> i64 { return x + 1 }",
            "fn add17(x: i64, y: i64) -> i64 { return x + y }",
        ),
    );
    let main = fs::read_to_string(p.0.join("main.mg")).unwrap();
    p.write("main.mg", &main.replace("lib.add17(x)", "lib.add17(x, 9)"));
    let after = build(&p, "--dev", false, 104);
    assert!(shards(&before) >= 2);
    assert_eq!(shards(&before), shards(&after));
    assert!(after.units.iter().any(|s| s == "helpers.c"));
    assert!(!after.units.iter().any(|s| s == "rt.c"));
    assert_eq!(before.linked.intersection(&after.linked).count(), 1);
}
