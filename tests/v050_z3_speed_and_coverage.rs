pub mod common;

use common::{Project, proof};
use magic_compiler::{ast, check, lexer, mir, parser::Parser, prove::prove_program_with_facts};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

const LINEAR: &str = r#"fn triple(x: i64) -> i64 {
    requires x >= 1 and x <= 8
    ensures result == 3 * x
    ensures result >= 3
    ensures result <= 24
    let y = x + x
    return y + x
}
"#;
const SCAN: &str = r#"fn scan(xs: [i64], start: i64, n: i64) -> i64 {
    requires start >= 0 and start <= n and n < xs.len() and n <= 1000000
    ensures 0 <= result and result <= n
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
const LABEL: &str = r#"fn label(s: str, n: i64) -> i64 {
    requires 0 <= n and n <= 200 and s.len() <= 500
    ensures result == s.len() + n
    ensures result >= n
    ensures result >= s.len()
    ensures result <= 700
    assert s.len() >= 0
    return s.len() + n
}
"#;

fn traced(src: &str, unknown: bool, passed: bool) -> (String, Vec<String>) {
    let p = Project::new(src);
    p.write("solver", r#"#!/bin/sh
set -eu
echo start >> launches
(
logic=unset
while IFS= read -r line; do
    case "$line" in
      "(set-logic "*) logic="$line" ;;
      "(reset)") logic=unset ;;
      "(check-sat)") echo "$logic" >> queries ;;
    esac
    printf '%s\n' "$line"
done
) | z3 "$@" | while IFS= read -r reply; do
    if [ "$INJECT" = 1 ] && { [ "$reply" = unsat ] || [ "$reply" = sat ]; } && mkdir injected 2>/dev/null; then
        echo unknown
    else
        printf '%s\n' "$reply"
    fi
done
"#);
    fs::set_permissions(p.0.join("solver"), fs::Permissions::from_mode(0o755)).unwrap();
    let out = p
        .magic("check")
        .env("MAGIC_Z3", p.0.join("solver"))
        .env("MAGIC_PROVE_JOBS", "1")
        .env("INJECT", if unknown { "1" } else { "0" })
        .args(["main.mg", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(i32::from(!passed)), "{out:?}");
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(
        report.contains(&format!("\"ok\":{passed}")) && !report.contains("\"cached\":true"),
        "{report}"
    );
    if unknown {
        assert!(p.0.join("injected").is_dir());
    }
    let queries = fs::read_to_string(p.0.join("queries")).unwrap_or_default();
    if queries.is_empty() {
        assert!(!p.0.join("launches").exists(), "unnecessary solver startup");
    }
    (report, queries.lines().map(str::to_owned).collect())
}

#[test]
fn trivial_obligations_are_counted_without_starting_z3() {
    let src = r#"fn small(x: u8, y: i64, xs: [i64]) -> i64 {
    ensures result == y
    assert x >= 0
    assert x <= 255
    assert xs.len() >= 0
    assert y == y
    assert 2 + 3 == 5
    return y
}"#;
    let (json, calls) = traced(src, false, true);
    assert!(json.contains("\"obligations\":7,"), "{json}");
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn trivial_rules_do_not_accept_near_misses() {
    for (claim, witness) in [
        ("x < 255", "\"x\":\"255\""),
        ("xs.len() > 0", "\"xs.len()\":\"0\""),
        ("y >= 0", "\"y\":\"-1\""),
    ] {
        let s = format!("fn bad(x: u8, y: i64, xs: [i64]) {{ requires y == -1; assert {claim} }}");
        let json = proof(&s, "bad", false);
        assert!(json.contains("z3: sat") && json.contains(witness), "{json}");
    }
}

#[test]
fn one_check_for_all_six_linear_goals() {
    let (json, calls) = traced(LINEAR, false, true);
    assert!(json.contains("\"obligations\":6,"), "{json}");
    assert_eq!(calls.len(), 1, "{calls:?}");
}

#[test]
fn pooled_logic_tracks_each_functions_theory() {
    let mut src = LINEAR.to_owned();
    for (i, extra) in [
        r#"fn grow(s: str) -> str {
            requires s.len() < 30
            ensures result.len() <= 30
            return s + "x"
        }"#,
        "fn square(x: i64) -> i64 { requires x >= 1 and x <= 10; ensures result <= 100; return x * x }",
        "fn pick(xs: [i64]) -> i64 { requires xs.len() > 0; requires forall i in 0..xs.len() { xs[i] > 0 }; ensures result >= 1; return xs[0] }",
    ].iter().enumerate() {
        src.push_str(extra);
        src.push('\n');
        src.push_str(&LINEAR.replace("triple", &format!("next{i}")));
    }
    let (json, calls) = traced(&src, false, true);
    assert_eq!(json.matches("\"passed\":true").count(), 7);
    let lia = "(set-logic QF_LIA)";
    let all = "(set-logic ALL)";
    assert_eq!(calls, [lia, all, lia, all, lia, all, lia]);
}

#[test]
fn unknown_batch_is_retried_and_never_trusted() {
    let (_, queries) = traced(LINEAR, true, true);
    assert!(queries.len() > 1, "{queries:?}");
    let bad = LINEAR.replace("<= 24", "<= 23");
    let (json, _) = traced(&bad, true, false);
    failure(&json, 5);
}

fn failure(row: &str, line: usize) {
    assert!(
        row.contains(&format!(
            "\"reason\":\"ensures at line {line}: (result <= 23) (z3: sat)\""
        )) && row.contains("\"x\":\"8\"")
            && row.contains("\"y\":\"16\""),
        "{row}"
    );
}

#[test]
fn sat_fallback_localizes_and_preserves_watches() {
    let (json, queries) = traced(&LINEAR.replace("<= 24", "<= 23"), false, false);
    failure(&json, 5);
    assert!(queries.len() >= 2);
}

fn portfolio(mixed: bool) -> (String, Vec<(String, usize, Option<usize>)>) {
    let mut src = String::new();
    let mut cases = vec![];
    for i in 0..24 {
        for (name, text, count) in [("triple", LINEAR, 6), ("scan", SCAN, 10), ("label", LABEL, 7)] {
            let id = format!("{name}_{i}");
            let mut body = text.replace(name, &id);
            let line =
                (mixed && name == "triple" && [0, 11, 23].contains(&i)).then(|| src.lines().count() + 5);
            if line.is_some() {
                body = body.replace("<= 24", "<= 23");
            }
            cases.push((id, count, line));
            src.push_str(&body);
        }
    }
    (src, cases)
}

#[test]
fn uncached_portfolio() {
    let strict = std::env::var("MAGIC_BENCH_STRICT").as_deref() == Ok("1");
    let measure = strict || std::env::var("MAGIC_MEASURE").as_deref() == Ok("1");
    assert!(
        !measure || !cfg!(debug_assertions),
        "use cargo test --release for timing"
    );
    let mut medians = vec![];
    for mixed in [false, true] {
        let (src, cases) = portfolio(mixed);
        let p = Project::new(&src);
        let mut cmd = p.magic("check");
        cmd.env("MAGIC_PROVE_JOBS", "1").args(["main.mg", "--json"]);
        let mut times = vec![];
        for round in 0..=if measure { 5 } else { 1 } {
            let start = Instant::now();
            let out = cmd.output().unwrap();
            let ns = start.elapsed().as_nanos();
            assert_eq!(out.status.code(), Some(i32::from(mixed)), "{out:?}");
            let report = String::from_utf8(out.stdout).unwrap();
            let rows: Vec<_> = report.split("{\"fn\":\"").skip(1).collect();
            assert_eq!(rows.len(), 72, "{report}");
            for (row, (id, count, line)) in rows.iter().zip(&cases) {
                let ok = line.is_none();
                assert!(
                    row.starts_with(&format!(
                        "{id}\",\"passed\":{ok},\"cached\":false,\"obligations\":{count},"
                    )),
                    "{row}"
                );
                if let Some(n) = line {
                    failure(row, *n);
                } else {
                    assert!(row.contains("\"reason\":null,\"counterexample\":{}"), "{row}");
                }
            }
            if round != 0 {
                times.push(ns);
            }
        }
        times.sort_unstable();
        eprintln!("72 functions, 552 obligations, mixed={mixed}, wall ns={times:?}");
        medians.push(times[times.len() / 2]);
    }
    if strict {
        assert!(
            medians[0] * 3 <= 93_897_258 && medians[1] * 3 <= 179_125_901,
            "{medians:?}"
        );
    }
}

#[test]
fn every_verified_site_lowers_to_proven_and_failure_licenses_nothing() {
    let src = r#"fn copy(mut xs: [i64], i: i64) -> i64 {
    requires i >= 0 and i < xs.len() and i <= 1000
    ensures result == i + 2
    xs[i] = i + 1
    return xs[i] + 1
}"#;
    for good in [true, false] {
        let s = if good {
            src.to_owned()
        } else {
            src.replace("i + 2", "i + 3")
        };
        let mut ast = Parser::new(lexer::lex(&s).unwrap()).parse_program().unwrap();
        let n = ast::assign_expr_ids(&mut ast);
        let (errors, info, program) = check::check_program(&ast, n);
        assert!(errors.is_empty(), "{errors:?}");
        let (results, facts) = prove_program_with_facts(&program, &info, false);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].passed, good, "{results:?}");
        assert_eq!(facts.sites.len(), if good { 4 } else { 0 }, "{facts:?}");
        for site in &facts.sites {
            assert!(site.func == "copy" && site.signed && site.width_bits == 64 && site.occurrence == 0);
        }
        let lowered = mir::lower_program_with_facts(&program, &info, &facts);
        let f = lowered.funcs.iter().find(|f| f.name == "copy").unwrap();
        let expected = if good {
            mir::Check::Proven
        } else {
            mir::Check::Runtime
        };
        let mut checks = vec![];
        for stmt in &f.body {
            match stmt {
                mir::MirStmt::SliceSet { check, val, .. } => {
                    checks.push(*check);
                    if let mir::MirExprKind::BinOp { check, .. } = val.kind {
                        checks.push(check);
                    }
                }
                mir::MirStmt::Return { val: Some(val), .. } => {
                    if let mir::MirExprKind::BinOp { lhs, check, .. } = &val.kind {
                        checks.push(*check);
                        if let mir::MirExprKind::SliceGet { check, .. } = lhs.kind {
                            checks.push(check);
                        }
                    }
                }
                _ => {}
            }
        }
        assert_eq!(checks, [expected; 4], "{facts:?} {f:?}");
    }
}

const EACH: &str = r#"fn visit(xs: [i64]) -> i64 {
    requires forall k in 0..xs.len() { xs[k] >= 0 }
    ensures result == xs.len()
    let mut seen = 0
    for item in xs {
        invariant 0 <= seen and seen <= xs.len()
        assert seen < xs.len()
        assert item == xs[seen]
        assert item >= 0
        seen += 1
    }
    return seen
}"#;

#[test]
fn foreach_uses_the_current_element_and_inductive_cursor() {
    proof(EACH, "visit", true);
}

#[test]
fn foreach_empty_and_nonempty_postconditions_are_checked() {
    for (len, wrong) in [(0, "result > 0"), (2, "result == 1")] {
        let bad = EACH.replace(
            "ensures result == xs.len()",
            &format!("requires xs.len() == {len}\n    ensures {wrong}"),
        );
        let report = proof(&bad, "visit", false);
        assert!(
            report.contains("ensures at line 4")
                && report.contains("z3: sat")
                && report.contains(&format!("\"xs.len()\":\"{len}\"")),
            "{report}"
        );
    }
}

#[test]
fn foreach_does_not_invent_facts_about_elements() {
    let s = r#"fn first(xs: [i64]) {
        requires xs.len() == 1 and xs[0] == -7
        for item in xs { assert item >= 0 }
    }"#;
    let report = proof(s, "first", false);
    assert!(
        report.contains("assert") && report.contains("z3: sat") && report.contains("\"item\":\"-7\""),
        "{report}"
    );
}

const ARENA: &str = r#"fn fill(cap: i64) -> i64 {
    requires 0 <= cap and cap <= 100
    ensures result <= cap
    ensures cap > 0 => result == 1
    arena {
        let xs: [i64] = arena.list(cap)
        assert xs.len() == 0
        if xs.len() < cap { xs.push(7) }
        assert xs.len() <= cap
        if xs.len() > 0 { assert xs[0] == 7 }
        return xs.len()
    }
}"#;

#[test]
fn guarded_arena_push_preserves_length_bound_and_value() {
    proof(ARENA, "fill", true);
}

#[test]
fn capacity_must_be_proved_at_allocation_and_each_push() {
    for (cap, body) in [
        (-1, ""),
        (0, "xs.push(1)"),
        (1, "xs.push(1); xs.push(2)"),
        (1, "let alias = xs; xs.push(1); alias.push(2)"),
    ] {
        let s = format!(
            "fn bad(cap: i64) {{ requires cap == {cap}; arena {{ let xs: [i64] = arena.list(cap); {body} }} }}"
        );
        let json = proof(&s, "bad", false);
        assert!(
            json.contains("capacity")
                && json.contains("z3: sat")
                && json.contains(&format!("\"cap\":\"{cap}\"")),
            "{json}"
        );
    }
}

#[test]
fn forall_elements_can_discharge_a_plain_collection_loop() {
    let s = r#"fn bounded(xs: [i64]) -> bool {
        requires forall k in 0..xs.len() { xs[k] <= 25 }
        ensures result
        for item in xs { assert item <= 25 }
        return true
    }"#;
    proof(s, "bounded", true);
}

#[test]
fn arena_capacity_survives_repeated_guarded_pushes() {
    let src = r#"fn bounded(cap: i64) -> i64 {
        requires 0 <= cap and cap <= 16
        ensures result <= cap and result >= 0
        arena {
            let xs: [i64] = arena.list(cap)
            let mut i = 0
            while i < 20 {
                invariant 0 <= i and i <= 20
                invariant 0 <= xs.len() and xs.len() <= cap
                if xs.len() < cap { xs.push(i) }
                i += 1
            }
            return xs.len()
        }
    }"#;
    proof(src, "bounded", true);
}
