use magic_compiler::{
    ast::*,
    check::{self, Diagnostic},
    lexer,
    parser::Parser,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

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

fn checked(src: &str) -> (Vec<Diagnostic>, check::TypeInfo, Program) {
    let (p, n) = parse(src);
    check::check_program(&p, n)
}

fn diag_tuples(ds: &[Diagnostic]) -> Vec<(&'static str, usize, String)> {
    ds.iter().map(|d| (d.code, d.line, d.func.clone())).collect()
}

fn run_alias_timed(src: &str) -> (Vec<Diagnostic>, HashMap<String, HashSet<usize>>, f64) {
    let (p, count) = parse(src);
    let (_errors, inner, cp) = check::check_program(&p, count);
    let ti = TypeInfo {
        inner,
        source_labels: HashMap::new(),
    };
    let mut diags = Vec::new();
    let start = Instant::now();
    let summary = alias::check_mut_aliases(&cp, &ti, &mut diags);
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    (diags, summary, ms)
}

#[test]
fn b1_diagnostic_equivalence_across_all_triggers() {
    let src = r#"struct Boxed { xs: [i64] }
impl Boxed {
    fn take_two(mut self, mut other: Boxed) {}
    fn noalias_m(noalias readonly self, readonly other: Boxed) {}
}
extern "C" fn ext_mut(mut a: i64, mut b: i64)
fn ro_direct(readonly xs: [i64]) { xs.push(1) }
fn ro_escape(readonly xs: [i64]) -> [i64] { return xs }
fn ro_and_mut(readonly a: [i64], b: [i64]) { b.push(1) }
fn call_ro_and_mut(xs: [i64]) { ro_and_mut(xs, xs) }
fn take_noalias(noalias readonly a: [i64], readonly b: [i64]) {}
fn call_noalias(xs: [i64]) { take_noalias(xs, xs) }
fn call_pipe_noalias(xs: [i64]) { xs |> take_noalias(xs) }
fn take_mut_two(mut a: [i64], mut b: [i64]) {}
fn call_mut_two(xs: [i64]) { let mut a = xs; take_mut_two(mut a, mut a) }
fn call_method_mut(xs: [i64]) { let mut b = Boxed(xs: xs); b.take_two(mut b) }
fn call_method_pipe(xs: [i64]) { let b = Boxed(xs: xs); b |> noalias_m(b) }
fn call_extern_mut() needs { ffi } { let mut a = 1; ext_mut(mut a, mut a) }
fn cb_write(xs: [i64]) -> i64 { xs.push(1); return 0 }
fn ro_cb_write(readonly rows: [[i64]]) { let _ = rows.map(cb_write) }
fn view_freeze(xs: [u8]) { let v = bytes_view(xs); xs.push(u8(1)); let _ = v.len() }
fn view_pipe_freeze(xs: [u8]) { let v = xs |> bytes_view; xs.push(u8(1)); let _ = v.len() }
fn str_view_freeze() { let mut s = "a"; let v = str_view(s); s = "b"; let _ = v.len() }
fn plain_leaf(xs: [i64]) { xs.push(9) }
fn plain_caller(xs: [i64]) { plain_leaf(xs) }
"#;
    let (ds, mutations, _) = run_alias_timed(src);
    let codes: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
    assert_eq!(
        codes,
        vec![
            ("ro_direct", "readonly_mutation"),
            ("ro_escape", "readonly_escape"),
            ("call_ro_and_mut", "readonly_mutation"),
            ("call_noalias", "noalias_overlap"),
            ("call_pipe_noalias", "noalias_overlap"),
            ("call_mut_two", "mut_alias"),
            ("call_method_mut", "mut_alias"),
            ("call_method_pipe", "noalias_overlap"),
            ("call_extern_mut", "mut_alias"),
            ("ro_cb_write", "readonly_mutation"),
            ("view_freeze", "cannot_mutate_viewed"),
            ("view_pipe_freeze", "cannot_mutate_viewed"),
            ("str_view_freeze", "cannot_mutate_viewed"),
        ]
    );
    assert_eq!(mutations["plain_leaf"], HashSet::from([0]));
    assert_eq!(mutations["plain_caller"], HashSet::from([0]));
}

#[test]
fn b2_fallible_worker_spawn_zero_and_partial_workers() {
    let mut src = String::new();
    for i in 0..520 {
        if i % 17 == 0 {
            src.push_str(&format!("fn f{i}(readonly xs: [i64]) {{ xs.push(1) }}\n"));
        } else {
            src.push_str(&format!("fn f{i}(readonly xs: [i64]) {{ let _ = xs.len() }}\n"));
        }
    }
    let (p, count) = parse(&src);
    let (_errors, inner, cp) = check::check_program(&p, count);
    let ti = TypeInfo {
        inner,
        source_labels: HashMap::new(),
    };
    let (ap, graph) = alias::AliasProg::new(&cp, &ti);
    let n = graph.func_order.len();
    assert_eq!(n, 520);
    let summaries = vec![alias::FuncSummary::default(); n];
    let tasks: Vec<alias::DiagTask> = graph
        .func_order
        .iter()
        .enumerate()
        .filter(|&(u, _)| graph.can_emit_diags[u])
        .map(|(_, (key, fdef))| alias::DiagTask::Func(fdef, ap.display_name(key.as_ref())))
        .collect();
    assert_eq!(tasks.len(), 520);

    let mut serial = Vec::new();
    alias::run_diag_tasks_with(&ap, &summaries, &tasks, 1, &mut serial, |_, _| {
        panic!("serial should not spawn")
    });
    assert_eq!(serial.len(), 31);

    let mut zero_spawn = Vec::new();
    alias::run_diag_tasks_with(&ap, &summaries, &tasks, 4, &mut zero_spawn, |_, _| {
        Err(io::Error::new(io::ErrorKind::WouldBlock, "eagain"))
    });
    assert_eq!(diag_tuples(&zero_spawn), diag_tuples(&serial));

    let spawned_count = AtomicUsize::new(0);
    let mut partial_spawn = Vec::new();
    alias::run_diag_tasks_with(
        &ap,
        &summaries,
        &tasks,
        4,
        &mut partial_spawn,
        |scope, job| {
            let attempt = spawned_count.fetch_add(1, Ordering::Relaxed);
            if attempt == 0 {
                std::thread::Builder::new()
                    .spawn_scoped(scope, job)
                    .map(|_| ())
            } else {
                Err(io::Error::new(io::ErrorKind::WouldBlock, "eagain"))
            }
        },
    );
    assert_eq!(diag_tuples(&partial_spawn), diag_tuples(&serial));

    let mut normal_parallel = Vec::new();
    alias::run_diag_tasks_with(
        &ap,
        &summaries,
        &tasks,
        4,
        &mut normal_parallel,
        |scope, job| {
            std::thread::Builder::new()
                .spawn_scoped(scope, job)
                .map(|_| ())
        },
    );
    assert_eq!(diag_tuples(&normal_parallel), diag_tuples(&serial));
}

#[test]
fn b2_ulimit_nproc_512_functions_no_panic() {
    let bin = env!("CARGO_BIN_EXE_magic");
    let pid = std::process::id();
    let empty_path = std::env::temp_dir().join(format!("magic_b2_empty_{pid}.mg"));
    let ro_path = std::env::temp_dir().join(format!("magic_b2_ro_{pid}.mg"));

    let mut empty_src = String::new();
    let mut ro_src = String::new();
    for i in 0..512 {
        empty_src.push_str(&format!("fn f{i}() {{}}\n"));
        ro_src.push_str(&format!("fn f{i}(readonly xs: [i64]) {{ let _ = xs.len() }}\n"));
    }
    fs::write(&empty_path, empty_src).unwrap();
    fs::write(&ro_path, ro_src).unwrap();

    for path in [&empty_path, &ro_path] {
        let out = Command::new("bash")
            .args([
                "-c",
                "ulimit -u 1; exec \"$1\" check \"$2\"",
                "_",
                bin,
                path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "expected exit 0 under ulimit -u 1 for {}, got {:?}, stderr={stderr}",
            path.display(),
            out.status
        );
        assert!(!stderr.contains("failed to spawn thread"), "{stderr}");
    }

    let _ = fs::remove_file(&empty_path);
    let _ = fs::remove_file(&ro_path);
}

#[test]
fn b3_recursive_strong_rebind_order_independent() {
    let f_first = r#"fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn g(mut x: [i64], b: bool) { if b { f(x, false) }; x = [0] }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let g_first = r#"fn g(mut x: [i64], b: bool) { if b { f(x, false) }; x = [0] }
fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let (ds1, _, _) = checked(f_first);
    let (ds2, _, _) = checked(g_first);
    assert!(ds1.is_empty(), "f_first unexpected diags: {ds1:?}");
    assert!(ds2.is_empty(), "g_first unexpected diags: {ds2:?}");
}

#[test]
fn b3_recursive_conditional_rebind_rejected_both_orders() {
    let cond_ret_f_first = r#"fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn g(mut x: [i64], b: bool) { if b { f(x, false); return }; x = [0] }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let cond_ret_g_first = r#"fn g(mut x: [i64], b: bool) { if b { f(x, false); return }; x = [0] }
fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let cond_else_f_first = r#"fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn g(mut x: [i64], b: bool) { if b { f(x, false) } else { x = [0] } }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let cond_else_g_first = r#"fn g(mut x: [i64], b: bool) { if b { f(x, false) } else { x = [0] } }
fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let write_before_rebind_f_first = r#"fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn g(mut x: [i64], b: bool) { if b { f(x, false) }; x.push(2); x = [0] }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;
    let write_before_rebind_g_first = r#"fn g(mut x: [i64], b: bool) { if b { f(x, false) }; x.push(2); x = [0] }
fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }
fn user(readonly xs: [i64]) { f(xs, true) }
"#;

    for (label, src) in [
        ("cond_ret_f_first", cond_ret_f_first),
        ("cond_ret_g_first", cond_ret_g_first),
        ("cond_else_f_first", cond_else_f_first),
        ("cond_else_g_first", cond_else_g_first),
        ("write_before_rebind_f_first", write_before_rebind_f_first),
        ("write_before_rebind_g_first", write_before_rebind_g_first),
    ] {
        let (ds, _, _) = checked(src);
        let got: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
        assert_eq!(got, vec![("user", "readonly_mutation")], "{label}: {ds:?}");
    }
}

#[test]
fn b4_fuzz_body_distinct_allocations_and_overlap() {
    let ok_src = r#"fn make() -> [i64] { return [1] }
fn unrelated() { let _ = make() }
fn pair(noalias readonly a: [i64], readonly b: [i64]) {}
fuzz "fresh"(b: bool) { pair(make(), make()) }
"#;
    let (ds_ok, _, _) = checked(ok_src);
    assert!(ds_ok.is_empty(), "expected accept, got {ds_ok:?}");

    let bad_src = r#"fn make() -> [i64] { return [1] }
fn unrelated() { let _ = make() }
fn pair(noalias readonly a: [i64], readonly b: [i64]) {}
fuzz "same"(b: bool) { let a = make(); pair(a, a) }
"#;
    let (ds_bad, _, _) = checked(bad_src);
    let got: Vec<(&str, &str)> = ds_bad.iter().map(|d| (d.func.as_str(), d.code)).collect();
    assert_eq!(got, vec![("fuzz \"same\"", "noalias_overlap")]);
}

#[test]
fn b5_branch_value_join_correctness() {
    let src = r#"struct Holder { xs: [i64] }
fn reset(mut a: [i64]) { a = [0] }
fn disjoint_arms_bad(readonly xs: [i64], b: bool) {
    let mut a = xs
    let mut c = xs
    if b { a = [1] } else { c = [2] }
    a.push(3)
    c.push(4)
}
fn both_arms_overwrite_ok(readonly xs: [i64], b: bool) {
    let mut a = xs
    if b { a = [1] } else { a = [2] }
    a.push(3)
}
fn field_one_arm_bad(readonly xs: [i64], b: bool) {
    let mut h = Holder(xs: xs)
    if b { h.xs = [1] }
    h.xs.push(2)
}
fn field_both_arms_ok(readonly xs: [i64], b: bool) {
    let mut h = Holder(xs: xs)
    if b { h.xs = [1] } else { h.xs = [2] }
    h.xs.push(3)
}
fn wrap_rebind_one_arm(xs: [i64], b: bool) {
    let mut a = xs
    if b { reset(mut a) }
    a.push(1)
}
fn callee_rebind_one_arm_bad(readonly xs: [i64], b: bool) {
    wrap_rebind_one_arm(xs, b)
}
fn wrap_rebind_both_arms(xs: [i64], b: bool) {
    let mut a = xs
    if b { reset(mut a) } else { reset(mut a) }
    a.push(1)
}
fn callee_rebind_both_arms_ok(readonly xs: [i64], b: bool) {
    wrap_rebind_both_arms(xs, b)
}
fn early_return_else_ok(readonly xs: [i64], b: bool) {
    let mut a = xs
    if b { return } else { a = [1] }
    a.push(2)
}
fn early_return_then_bad(readonly xs: [i64], b: bool) {
    let mut a = xs
    if b { a = [1]; return }
    a.push(2)
}
fn nested_if_and_loop_bad(readonly xs: [i64], b: bool, c: bool, n: i64) {
    let mut a = [0]
    if b {
        if c {
            for i in 0..n { a = xs }
        }
    }
    a.push(1)
}
fn match_arms_partial_and_return(readonly xs: [i64], x: Option<i64>) {
    let mut a = xs
    let mut b = xs
    match x {
        Some(_) => { a = [1]; b = [2] }
        None => { a = [3] }
    }
    a.push(4)
    b.push(5)
}
fn match_arm_return_ok(readonly xs: [i64], x: Option<i64>) {
    let mut a = xs
    match x {
        Some(_) => { return }
        None => { a = [1] }
    }
    a.push(2)
}
"#;
    let (ds, _, _) = checked(src);
    let got: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
    assert_eq!(
        got,
        vec![
            ("disjoint_arms_bad", "readonly_mutation"),
            ("disjoint_arms_bad", "readonly_mutation"),
            ("field_one_arm_bad", "readonly_mutation"),
            ("callee_rebind_one_arm_bad", "readonly_mutation"),
            ("early_return_then_bad", "readonly_mutation"),
            ("nested_if_and_loop_bad", "readonly_mutation"),
            ("match_arms_partial_and_return", "readonly_mutation"),
        ]
    );
}

fn many_branches_src(n: usize) -> String {
    let mut src = String::from("fn many(b: bool) {\n");
    for i in 0..n {
        src.push_str(&format!("let a{i} = [1]; if b {{ a{i}.push(2) }}\n"));
    }
    src.push_str("}\n");
    src
}

fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[xs.len() / 2]
}

#[test]
fn b5_many_branches_scales_linearly() {
    let mut medians = Vec::new();
    for n in [1000usize, 2000, 4000] {
        let src = many_branches_src(n);
        let mut samples = Vec::new();
        for _ in 0..3 {
            let (diags, summary, ms) = run_alias_timed(&src);
            assert!(diags.is_empty(), "{diags:?}");
            assert!(summary.is_empty(), "{summary:?}");
            samples.push(ms);
        }
        let m = median(samples);
        eprintln!("b5_many_branches n={n} alias_ms={m:.3}");
        medians.push((n, m));
    }
    let ms_1000 = medians[0].1;
    let ms_2000 = medians[1].1;
    let ms_4000 = medians[2].1;
    assert!(
        ms_4000 <= 50.0,
        "4000-branch alias pass too slow: {ms_4000:.3} ms (1000={ms_1000:.3}, 2000={ms_2000:.3})"
    );
    assert!(
        ms_4000 <= 3.5 * ms_2000 + 5.0,
        "4000-branch alias pass non-linear: 1000={ms_1000:.3} -> 2000={ms_2000:.3} -> 4000={ms_4000:.3}"
    );
}

#[test]
fn b3_forwarding_helper_two_fn_cycle_order_independent() {
    let g_def = "fn g(mut x: [i64], b: bool) { h(mut x, b) }\n";
    let h_ok = "fn h(mut x: [i64], b: bool) { if b { g(mut x, false) }; x = [0] }\n";
    let h_cond = "fn h(mut x: [i64], b: bool) { if b { g(mut x, false) } else { x = [0] } }\n";
    let h_push = "fn h(mut x: [i64], b: bool) { if b { g(mut x, false) }; x.push(2); x = [0] }\n";
    let tail = "fn f(xs: [i64]) { let mut x = xs; g(mut x, true); x.push(1) }\nfn user(readonly xs: [i64]) { f(xs) }\n";

    for (label, src) in [
        ("ok_g_first", format!("{g_def}{h_ok}{tail}")),
        ("ok_h_first", format!("{h_ok}{g_def}{tail}")),
    ] {
        let (ds, _, _) = checked(&src);
        assert!(ds.is_empty(), "{label} unexpected diags: {ds:?}");
    }

    for (label, src) in [
        ("cond_g_first", format!("{g_def}{h_cond}{tail}")),
        ("cond_h_first", format!("{h_cond}{g_def}{tail}")),
        ("push_g_first", format!("{g_def}{h_push}{tail}")),
        ("push_h_first", format!("{h_push}{g_def}{tail}")),
    ] {
        let (ds, _, _) = checked(&src);
        let got: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
        assert_eq!(got, vec![("user", "readonly_mutation")], "{label}: {ds:?}");
    }
}

#[test]
fn b3_forwarding_helper_three_fn_cycle_all_six_permutations() {
    let f_def = "fn f(xs: [i64], b: bool) { let mut x = xs; g(mut x, b); x.push(1) }\n";
    let g_def = "fn g(mut x: [i64], b: bool) { h(mut x, b) }\n";
    let h_ok = "fn h(mut x: [i64], b: bool) { if b { f(x, false) }; x = [0] }\n";
    let h_cond = "fn h(mut x: [i64], b: bool) { if b { f(x, false) } else { x = [0] } }\n";
    let h_push = "fn h(mut x: [i64], b: bool) { if b { f(x, false) }; x.push(2); x = [0] }\n";
    let user = "fn user(readonly xs: [i64]) { f(xs, true) }\n";
    let perms = [
        [0usize, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];

    let ok_defs = [f_def, g_def, h_ok];
    for p in perms {
        let src = format!("{}{}{}{user}", ok_defs[p[0]], ok_defs[p[1]], ok_defs[p[2]]);
        let (ds, _, _) = checked(&src);
        assert!(ds.is_empty(), "ok perm {p:?} unexpected diags: {ds:?}");
    }

    for (kind, h_bad) in [("cond", h_cond), ("push", h_push)] {
        let bad_defs = [f_def, g_def, h_bad];
        for p in perms {
            let src = format!(
                "{}{}{}{user}",
                bad_defs[p[0]], bad_defs[p[1]], bad_defs[p[2]]
            );
            let (ds, _, _) = checked(&src);
            let got: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
            assert_eq!(
                got,
                vec![("user", "readonly_mutation")],
                "{kind} perm {p:?}: {ds:?}"
            );
        }
    }
}

#[test]
fn strong_field_rebind_through_callee() {
    let ok_both_arms = r#"struct Holder { xs: [i64] }
fn reset(mut a: [i64]) { a = [0] }
fn wrap(xs: [i64], b: bool) {
    let mut h = Holder(xs: xs)
    if b { reset(mut h.xs) } else { reset(mut h.xs) }
    h.xs.push(1)
}
fn user(readonly xs: [i64]) { wrap(xs, true) }
"#;
    let ok_uncond = r#"struct Holder { xs: [i64] }
fn reset(mut a: [i64]) { a = [0] }
fn wrap(xs: [i64]) {
    let mut h = Holder(xs: xs)
    reset(mut h.xs)
    h.xs.push(1)
}
fn user(readonly xs: [i64]) { wrap(xs) }
"#;
    let bad_one_arm = r#"struct Holder { xs: [i64] }
fn reset(mut a: [i64]) { a = [0] }
fn wrap(xs: [i64], b: bool) {
    let mut h = Holder(xs: xs)
    if b { reset(mut h.xs) }
    h.xs.push(1)
}
fn user(readonly xs: [i64]) { wrap(xs, true) }
"#;
    let bad_cond_callee = r#"struct Holder { xs: [i64] }
fn maybe_reset(mut a: [i64], b: bool) { if b { a = [0] } }
fn wrap(xs: [i64], b: bool) {
    let mut h = Holder(xs: xs)
    maybe_reset(mut h.xs, b)
    h.xs.push(1)
}
fn user(readonly xs: [i64]) { wrap(xs, true) }
"#;
    let bad_indexed = r#"struct Holder { xs: [i64] }
fn reset(mut a: [i64]) { a = [0] }
fn wrap(xs: [i64]) {
    let mut hs = [Holder(xs: xs)]
    reset(mut hs[0].xs)
    hs[0].xs.push(1)
}
fn user(readonly xs: [i64]) { wrap(xs) }
"#;

    for (label, src) in [("ok_both_arms", ok_both_arms), ("ok_uncond", ok_uncond)] {
        let (ds, _, _) = checked(src);
        assert!(ds.is_empty(), "{label} unexpected diags: {ds:?}");
    }
    for (label, src) in [
        ("bad_one_arm", bad_one_arm),
        ("bad_cond_callee", bad_cond_callee),
        ("bad_indexed", bad_indexed),
    ] {
        let (ds, _, _) = checked(src);
        let got: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
        assert_eq!(got, vec![("user", "readonly_mutation")], "{label}: {ds:?}");
    }
}

fn callbacks_src(n: usize) -> String {
    let mut src = String::from("fn work() {\nlet xs = [1, 2]\n");
    for i in 0..n {
        src.push_str(&format!("let x{i} = [xs.map(|v| v + 1).len()]\n"));
    }
    src.push_str("}\n");
    src
}

#[test]
fn callback_repeated_in_growing_scope_scales_linearly() {
    let mut medians = Vec::new();
    for n in [500usize, 1000, 2000] {
        let src = callbacks_src(n);
        let (p, count) = parse(&src);
        let (errors, inner, cp) = check::check_program(&p, count);
        assert!(errors.is_empty(), "{errors:?}");
        let ti = TypeInfo {
            inner,
            source_labels: HashMap::new(),
        };
        let mut samples = Vec::new();
        for _ in 0..5 {
            let mut diags = Vec::new();
            let start = Instant::now();
            let summary = alias::check_mut_aliases(&cp, &ti, &mut diags);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            assert!(diags.is_empty(), "{diags:?}");
            assert!(summary.is_empty(), "{summary:?}");
            samples.push(ms);
        }
        let m = median(samples);
        eprintln!("callbacks n={n} alias_ms={m:.3}");
        medians.push((n, m));
    }
    let ms_500 = medians[0].1;
    let ms_1000 = medians[1].1;
    let ms_2000 = medians[2].1;
    assert!(
        ms_2000 <= 25.0,
        "2000-callback alias pass too slow: {ms_2000:.3} ms (500={ms_500:.3}, 1000={ms_1000:.3})"
    );
    assert!(
        ms_2000 <= 3.5 * ms_1000 + 3.0,
        "2000-callback alias pass non-linear: 500={ms_500:.3} -> 1000={ms_1000:.3} -> 2000={ms_2000:.3}"
    );
}

#[test]
fn callback_fixpoint_catches_readonly_alias_mutation() {
    let src = r#"struct Chain { a: [i64], b: [i64], c: [i64] }
fn rotate(mut s: Chain, v: i64) -> i64 {
    s.a = s.b
    s.b = s.c
    return v
}
fn work_direct(ro: [i64], xs: [i64]) {
    let mut s = Chain(a: [0], b: [1], c: ro)
    let _ = xs.map(|v| rotate(mut s, v))
    s.a.push(9)
}
fn cb_direct(readonly ro: [i64], xs: [i64]) {
    work_direct(ro, xs)
}
fn work_inside_if(ro: [i64], xs: [i64], flag: bool) {
    let mut s = Chain(a: [0], b: [1], c: ro)
    if flag {
        let _ = xs.map(|v| rotate(mut s, v))
    }
    s.a.push(9)
}
fn cb_inside_if(readonly ro: [i64], xs: [i64], flag: bool) {
    work_inside_if(ro, xs, flag)
}
fn cb_heap_step(rows: [[i64]], ro: [i64], v: i64) -> i64 {
    rows.push(ro)
    return v
}
fn cb_heap_bad(readonly ro: [i64], xs: [i64]) {
    let rows: [[i64]] = []
    let _ = xs.map(|v| cb_heap_step(rows, ro, v))
    rows[0].push(1)
}
"#;
    let (ds, _, _) = checked(src);
    let got: Vec<(&str, &str)> = ds.iter().map(|d| (d.func.as_str(), d.code)).collect();
    assert_eq!(
        got,
        vec![
            ("cb_direct", "readonly_mutation"),
            ("cb_inside_if", "readonly_mutation"),
            ("cb_heap_bad", "readonly_escape"),
            ("cb_heap_bad", "readonly_mutation"),
        ]
    );
}
