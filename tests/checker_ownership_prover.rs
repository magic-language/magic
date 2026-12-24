pub mod common;

use common::{Project, accepts, check, proof, rejects};

#[test]
fn diagnostics_identify_static_errors_before_proving() {
    for (source, code) in [
        ("fn bad() -> bool { return 42 }", "type_mismatch"),
        ("fn f(x: i64) {} fn bad() { f() }", "arity_mismatch"),
        ("fn bad(flag: bool) -> i64 { if flag { return 1 } }", "missing_return"),
        ("fn bad(x: Option<i64>) -> i64 { return match x { Some(v) => v } }", "non_exhaustive_match"),
        ("fn bad() { let n: u8 = 256 }", "literal_out_of_range"),
        ("fn bad() { let v = unknown }", "unbound_name"),
        ("fn bad() needs { async } { let ch = chan(1) }", "type_inference"),
        ("fn bad(x: i64) { x = 1 }", "cannot_mutate_borrow"),
        ("fn bad(x: Option<i64>) -> i64 { return x? }", "invalid_try"),
    ] {
        rejects(source, code);
    }
}

#[test]
fn generic_constraints_propagate_from_calls_and_expected_types() {
    let defs = r#"
struct Slot<T> { item: T }
fn choose<T>(a: T, b: T, first: bool) -> T {
    return if first { a } else { b }
}
"#;
    accepts(&format!("{defs}\nfn good() -> Slot<u8> {{ return Slot(item: choose(1, u8(2), true)) }}"));
    rejects(&format!("{defs}\nfn bad() {{ let x = choose(1, true, false) }}"), "type_mismatch");
    rejects("fn bad() { let item: u8 = 256 }", "literal_out_of_range");
}

#[test]
fn private_names_stay_local_to_their_defining_module() {
    let p = Project::new("import lib/rates as rates\nfn total() -> i64 { return rates.quote() }\n");
    p.write("lib/rates.mg", "priv fn cost() -> i64 { return 7 }\nfn quote() -> i64 { return cost() }\n");
    p.cli("check", &["main.mg"], 0);
    p.write("main.mg", "import lib/rates as rates\nfn total() -> i64 { return rates.cost() }\n");
    let err = p.cli("check", &["main.mg", "--json"], 1);
    assert!(String::from_utf8_lossy(&err.stdout).contains("\"code\":\"private_function\""), "{err:?}");
}

#[test]
fn effects_are_transitive_and_surplus_grants_are_warnings() {
    let defs = r#"
fn load() -> Result<str, str> needs { fs } { return fs_read_text("queue") }
fn forward() -> Result<str, str> needs { fs } { return load() }
"#;
    rejects(&format!("{defs}\nfn bad() -> Result<str, str> {{ return forward() }}"), "missing_capability");
    let report = check(&format!("{defs}\nfn good() -> Result<str, str> needs {{ fs, io }} {{ return forward() }}"), 0);
    assert!(report.contains("\"code\":\"unused_need\""), "{report}");
    rejects("fn bad() { print(1) }", "missing_capability");
    rejects("fn bad() -> i64 { return now_ms() }", "missing_capability");
}

const ALIASES: &str = r#"
struct Pair {
    left: i64
    right: i64
}
fn update(mut a: i64, mut b: i64) { a += 1; b -= 1 }
fn relay(xs: [i64]) -> [i64] { return xs }
fn forward(xs: [i64]) -> [i64] { return relay(xs) }
fn store(mut rows: [[i64]], xs: [i64]) -> i64 { rows.push(xs); return rows.len() }
"#;

#[test]
fn aliasing_survives_projections_helper_calls_and_captures() {
    for body in [
        "let mut n = 3; update(mut n, mut n)",
        "let mut p = Pair(left: 1, right: 2); update(mut p.left, mut p.left)",
        "let mut ys = forward(xs); update(mut xs[0], mut ys[0])",
        "let mut rows = [xs]; update(mut xs[0], mut rows[0][0])",
        "let mut rows: [[i64]] = []; let n = store(mut rows, xs); update(mut rows[0][0], mut xs[0])",
        "let mut rows: [[i64]] = []; let ns = [1].map(|v| store(mut rows, xs)); update(mut xs[0], mut rows[0][0])",
        "let mut ys = [2]; for i in 0..2 { update(mut xs[0], mut ys[0]); ys = xs }",
        "let mut ys = [2]; while flag { ys = xs; break }; update(mut xs[0], mut ys[0])",
        "let mut ys = if flag { xs } else { [0] }; update(mut xs[0], mut ys[0])",
    ] {
        rejects(&format!("{ALIASES}\nfn exercise(flag: bool) {{ let mut xs = [1]; {body} }}"), "mut_alias");
    }
}

#[test]
fn disjoint_fields_and_independent_storage_can_be_mutated_together() {
    rejects(&format!("{ALIASES}\n{}", r#"
fn same_root() {
    let mut p = Pair(left: 1, right: 2)
    update(mut p.left, mut p.right)
}
"#), "mut_alias");
    accepts(&format!("{ALIASES}\n{}", r#"
fn good() {
    let mut p1 = Pair(left: 1, right: 2)
    let mut p2 = Pair(left: 3, right: 4)
    update(mut p1.left, mut p2.right)
    let mut xs = [3]
    let mut ys = xs.copy()
    update(mut xs[0], mut ys[0])
    let mut zs = xs
    zs = [9]
    update(mut xs[0], mut zs[0])
}
"#));
}

#[test]
fn arena_regions_cannot_escape_through_returns_or_outer_storage() {
    rejects("fn leak() -> [i64] { arena { let s = arena.slice(2, 0); return s } }", "arena_escape");
    rejects("fn leak() { let mut x = [1]; arena { x = arena.slice(2, 0) } }", "arena_escape");
    accepts("fn snapshot() -> [i64] { arena { let s = arena.slice(2, 0); return s.copy() } }");
}

const OWNERS: &str = r#"
linear struct Lease { id: i64 }
fn finish(move lease: Lease) { consume(move lease) }
"#;

#[test]
fn owners_cannot_be_dropped_overwritten_or_consumed_twice() {
    for (body, code) in [
        ("", "linear_not_consumed"),
        ("finish(move t); finish(move t)", "use_after_move"),
        ("finish(t)", "missing_move"),
        ("finish(move t); let n = t.id", "use_after_move"),
        ("defer finish(move t); finish(move t)", "use_after_move"),
        ("t = Lease(id: 2); finish(move t)", "linear_not_consumed"),
        ("if stop { return }; finish(move t)", "linear_not_consumed"),
        ("if stop { finish(move t) }", "linear_branch_mismatch"),
        ("let n = (t, 9).1", "linear_not_consumed"),
    ] {
        rejects(&format!("{OWNERS}\nfn close(stop: bool) {{ let mut t = Lease(id: 1); {body} }}"), code);
    }
}

#[test]
fn try_and_loop_edges_must_discharge_each_live_owner() {
    for function in [
        "fn f(v: Option<i64>) -> Option<i64> { let t = Lease(id: 1); let n = v?; finish(move t); return Some(n) }",
        "fn f(v: Result<i64, str>) -> Result<i64, str> { let t = Lease(id: 1); let n = v?; finish(move t); return Ok(n) }",
        "fn f() { for i in 0..2 { let t = Lease(id: i); if i == 1 { continue }; finish(move t) } }",
        "fn f() { for i in 0..2 { let t = Lease(id: i); if i == 1 { break }; finish(move t) } }",
        "fn f() { let t = Some(Lease(id: 1)); match t { Some(_) { return } None { return } } }",
        "fn f() { let t = Some(Lease(id: 1)); match t { _ { return } } }",
    ] {
        rejects(&format!("{OWNERS}\n{function}"), "linear_not_consumed");
    }
}

#[test]
fn cross_module_wrappers_do_not_grant_consumption_rights() {
    let issuer = r#"
module ledger {
    linear struct Hold { amount: i64 }
    fn issue() -> Hold { return Hold(amount: 4) }
    fn release(move h: Hold) { consume(move h) }
}
struct Envelope { hold: Hold }
"#;
    accepts(&format!("{issuer}\nfn ok() {{ let h = issue(); release(move h) }}"));
    for expr in ["Envelope(hold: issue())", "Some(issue())", "(issue(), 1)"] {
        rejects(&format!("{issuer}\nfn bad() {{ let item = {expr}; consume(move item) }}"), "private_linear_consume");
    }
}

#[test]
fn branches_loops_and_deferred_cleanup_consume_exactly_once() {
    accepts(&format!("{OWNERS}\n{}", r#"
fn settle(flag: bool, n: Option<i64>) -> Option<i64> {
    let start = Lease(id: 0)
    if flag { finish(move start) } else { consume(move start) }
    for i in 1..5 {
        let each = Lease(id: i)
        defer finish(move each)
        if i == 2 { continue }
        if i == 4 { break }
    }
    let last = Lease(id: 6)
    defer finish(move last)
    let v = n?
    return Some(v)
}
"#));
}

#[test]
fn z3_proves_struct_and_loop_invariants_with_postconditions() {
    let report = proof(r#"
struct Stock {
    units: i64
    invariant units >= 0
}
fn reserve(x: Stock, n: i64) -> Stock {
    requires n >= 0 and n <= x.units
    ensures result.units == x.units - n
    return Stock(units: x.units - n)
}
fn count(n: i64) -> i64 {
    requires n >= 0
    ensures result == n
    let mut i = 0
    while i < n {
        invariant 0 <= i and i <= n
        i += 1
    }
    return i
}
"#, "count", true);
    assert!(report.contains("\"fn\":\"reserve\",\"passed\":true"), "{report}");
    assert!(!report.contains("\"obligations\":0"), "{report}");
}

#[test]
fn z3_proves_old_values_and_bounded_quantifiers() {
    proof(r#"
fn increment(mut x: i64) {
    requires x < 100
    ensures x == old(x) + 1
    x += 1
}
"#, "increment", true);
    proof(r#"
fn bounds(n: i64) -> bool {
    requires n > 0 and n < 100
    ensures result
    let all = forall i in 0..n { i < n }
    let last = exists i in 0..=n { i == n }
    return all and last
}
"#, "bounds", true);
}

#[test]
fn false_postcondition_reports_a_concrete_counterexample() {
    let report = proof(r#"
fn identity(x: u8) -> u8 {
    ensures result < 255
    return x
}
"#, "identity", false);
    assert!(report.contains("ensures") && report.contains("\"x\":\"255\""), "{report}");
}

#[test]
fn contracts_cannot_assume_away_checked_arithmetic() {
    for (src, reason) in [
        ("fn bad(x: u8) -> u8 { ensures result + 1 > x; return x }", "ensures trap check"),
        ("fn bad(x: u8) -> u8 { ensures result >= x; return x + 1 }", "overflow check"),
        (r#"
fn next(x: u8) -> bool { requires x + 1 > x; return true }
fn bad() -> bool { ensures result; return next(255) }
"#, "requires trap check"),
        (r#"
fn bad(n: u8) -> u8 {
    ensures result == n
    let mut i: u8 = 0
    while i < n {
        invariant i <= n
        invariant i + 1 > i
        i += 1
    }
    return i
}
"#, "invariant"),
        (r#"
struct Meter {
    level: u8
    invariant level + 1 > level
}
fn bad() -> Meter { ensures true; return Meter(level: 255) }
"#, "invariant trap check"),
    ] {
        let report = proof(src, "bad", false);
        assert!(report.contains(reason) && report.contains("z3: sat"), "{report}");
    }
}

#[test]
fn quantifier_binders_and_shadowed_locals_are_distinct() {
    proof(r#"
fn shadow(i: i64) -> i64 {
    ensures result == i
    let saved = i
    let ok = forall i in 0..4 { i < 4 }
    return if ok { saved } else { 0 }
}
"#, "shadow", true);
    let report = proof(r#"
fn unrelated(__q_i_0: i64) -> bool {
    ensures result
    return forall i in 0..1 { i == __q_i_0 }
}
"#, "unrelated", false);
    assert!(report.contains("z3: sat") && report.contains("__q_i_0"), "{report}");
}

#[test]
fn recursive_preconditions_cannot_justify_themselves() {
    let report = proof(r#"
fn cycle(n: i64) -> bool {
    requires n == 0 or cycle(n - 1)
    return true
}
"#, "cycle", false);
    assert!(report.contains("recursive"), "{report}");
}

#[test]
fn malformed_patterns_and_declarations_report_parse_errors() {
    for source in [
        "fn bad(p: Option<i64>) { match p { Some(x { return } } }",
        "fn bad(p: Option<i64>) { match p { Some(Some(x)) { return } } }",
        "fn bad(p: Option<i64>) { match p { Some(x) if x > 0 { return } } }",
        "fn bad() { match (1, 2) { (a, b) { return } } }",
        "enum Choice<T> { Value(T) }",
        "fn bad() { let x = [1, 2 }",
    ] {
        let report = check(source, 1);
        assert!(report.contains("\"stage\":\"parse\"") && report.contains("line 1"), "{report}");
    }
}

#[test]
fn library_pipeline_preserves_verified_structure_and_rejects_bad_source() {
    let p = Project::new(r#"
fn prefix(n: i64) -> i64 {
    requires n >= 0
    ensures result == n
    let mut count = 0
    while count < n {
        invariant count >= 0
        invariant count <= n
        count += 1
    }
    return count
}
fn scratch() -> i64 {
    arena {
        let xs = arena.slice(3, 2)
        return xs.sum()
    }
}
"#);
    let file = p.0.join("main.mg");
    let path = file.to_str().unwrap();
    let mut program = magic_compiler::parse_file(path).unwrap();
    let mut invariants = Vec::new();
    magic_compiler::collect_loop_invariants(&program.funcs[0].body, &mut invariants);
    assert_eq!(invariants.len(), 2);
    assert!(!magic_compiler::uses_arena(&program.funcs[0].body));
    assert!(magic_compiler::uses_arena(&program.funcs[1].body));
    let count = magic_compiler::ast::assign_expr_ids(&mut program);
    let (diagnostics, info, concrete) = magic_compiler::check::check_program(&program, count);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let mir = magic_compiler::mir::lower_program(&concrete, &info);
    assert!(magic_compiler::mir_regions::check(&mir).is_empty());
    assert!(mir.funcs.iter().any(|f| f.name == "scratch"));
    p.write("main.mg", "fn broken() {");
    assert!(magic_compiler::parse_file(path).is_err());
}

#[test]
fn noalias_readonly_views_track_backing_storage() {
    let combine = r#"
fn combine(noalias readonly first: BytesView, readonly second: BytesView) -> i64 {
    return i64(first[0]) + i64(second[0])
}
"#;
    rejects(&format!(r#"{combine}
fn bad() -> i64 {{
    let data: [u8] = [42, 0]
    let first = bytes_view(data)
    let alias = data
    let second = bytes_view(alias).slice(0, 1)
    return combine(first, second)
}}
"#), "noalias_overlap");
    accepts(&format!(r#"{combine}
fn good() -> i64 {{
    let a: [u8] = [42]
    let b = a.copy()
    return combine(bytes_view(a), bytes_view(b))
}}
"#));
    rejects(r#"
fn combine(noalias readonly first: StrView, readonly second: StrView) -> i64 {
    return first.len() + second.len()
}
fn bad() -> i64 {
    let data = "same"
    return combine(str_view(data), str_view(data))
}
"#, "noalias_overlap");
    accepts(r#"
linear struct Lease { bytes: BytesView }
drop Lease(move resource) {
    assert resource.bytes.len() == 1
    consume(move resource)
}
fn good() {
    let data: [u8] = [42]
    scoped let resource = Lease(bytes: bytes_view(data))
}
"#);
}
