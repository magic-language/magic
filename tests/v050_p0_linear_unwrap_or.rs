pub mod common;

use common::{HOSTS, Project, accepts, check, parity, rejects};

const LINEAR: &str = r#"
linear struct Ticket { id: i64 }
fn discard(move t: Ticket) -> i64 {
    consume(move t)
    return 0
}
"#;

fn option_program(body: &str) -> String {
    format!("{LINEAR}\nfn main() needs {{ io }} {{\n    let ticket = Ticket(id: 1)\n    let v: Option<i64> = Some(9)\n    {body}\n}}\n")
}

fn result_program(body: &str) -> String {
    format!("{LINEAR}\nfn main() needs {{ io }} {{\n    let ticket = Ticket(id: 1)\n    let v: Result<i64, str> = Ok(9)\n    {body}\n}}\n")
}

#[test]
fn option_unwrap_or_lazy_default_cannot_move_linear_owner() {
    rejects(&option_program("print(v.unwrap_or(discard(move ticket)))"), "linear_branch_mismatch");
}

#[test]
fn result_unwrap_or_lazy_default_cannot_move_linear_owner() {
    rejects(&result_program("print(v.unwrap_or(discard(move ticket)))"), "linear_branch_mismatch");
}

#[test]
fn nested_move_inside_lazy_default_is_rejected() {
    rejects(&option_program("print(v.unwrap_or(1 + discard(move ticket)))"), "linear_branch_mismatch");
    rejects(&result_program("print(v.unwrap_or(discard(move ticket) + 1))"), "linear_branch_mismatch");
    rejects(
        &option_program("let inner: Option<i64> = None\n    print(v.unwrap_or(inner.unwrap_or(discard(move ticket))))"),
        "linear_branch_mismatch",
    );
}

#[test]
fn lazy_default_side_effects_stay_confined_to_the_none_and_err_arms() {
    parity(
        &HOSTS,
        &format!("{LINEAR}\n{}", r#"
fn lazy(n: i64) -> i64 needs { io } {
    print("evaluated")
    return n
}
fn main() needs { io } {
    let some: Option<i64> = Some(7)
    print(some.unwrap_or(lazy(0)))
    let none: Option<i64> = None
    print(none.unwrap_or(lazy(0)))
    let ok: Result<i64, str> = Ok(3)
    print(ok.unwrap_or(lazy(0)))
    let err: Result<i64, str> = Err("bad")
    print(err.unwrap_or(lazy(0)))
}
"#),
        "7\nevaluated\n0\n3\nevaluated\n0\n",
    );
}

#[test]
fn explicit_match_on_every_arm_consumes_the_ticket_on_all_engines() {
    parity(
        &HOSTS,
        &format!("{LINEAR}\n{}", r#"
fn main() needs { io } {
    let ticket = Ticket(id: 4)
    let v: Option<i64> = Some(9)
    let n = match v {
        Some(x) {
            consume(move ticket)
            x
        }
        None {
            consume(move ticket)
            0
        }
    }
    print(n)
}
"#),
        "9\n",
    );
}

#[test]
fn unwrap_or_on_non_linear_option_and_result_values_keeps_working() {
    parity(
        &HOSTS,
        r#"
fn classify(v: Option<i64>, d: Result<i64, str>) -> i64 {
    return v.unwrap_or(-1) + d.unwrap_or(-2)
}
fn main() needs { io } {
    let some: Option<i64> = Some(12)
    let none: Option<i64> = None
    let ok: Result<i64, str> = Ok(4)
    let err: Result<i64, str> = Err("miss")
    print(some.unwrap_or(1), none.unwrap_or(2), ok.unwrap_or(3), err.unwrap_or(4))
    print(classify(some, ok), classify(none, err))
}
"#,
        "12 2 4 4\n16 -3\n",
    );
}

#[test]
fn linear_typed_unwrap_or_is_still_refused() {
    rejects(
        &format!("{LINEAR}\n{}", r#"
fn main() needs { io } {
    let holder: Option<Ticket> = Some(Ticket(id: 5))
    let picked = holder.unwrap_or(Ticket(id: 6))
    consume(move picked)
}
"#),
        "linear_not_consumed",
    );
    rejects(
        &format!("{LINEAR}\n{}", r#"
fn make(move t: Ticket) -> Ticket { consume(move t); return Ticket(id: 7) }
fn main() needs { io } {
    let some: Option<i64> = Some(1)
    let ticket = Ticket(id: 8)
    let picked = some.unwrap_or(picked_id(move ticket))
    consume(move picked)
}
fn picked_id(move t: Ticket) -> i64 { consume(move t); return 9 }
"#),
        "linear_branch_mismatch",
    );
}

#[test]
fn diverging_lazy_default_does_not_join_the_success_branch() {
    let report = check(
        &format!("{LINEAR}\n{}", r#"
fn probe(v: Option<i64>) -> i64 {
    let ticket = Ticket(id: 2)
    let n = v.unwrap_or(match v {
        Some(x) => { consume(move ticket); return x }
        None => { consume(move ticket); return 0 }
    })
    return n
}
fn main() needs { io } { print(probe(Some(3))) }
"#),
        1,
    );
    assert!(!report.contains("linear_branch_mismatch"), "{report}");
    assert!(report.contains("linear_not_consumed"), "{report}");
}

#[test]
fn project_level_unwrap_or_programs_still_report_and_run_on_every_host() {
    let source = format!("{LINEAR}\n{}", r#"
fn classify(v: Option<i64>) -> i64 {
    return v.unwrap_or(-1)
}
fn main() needs { io } {
    assert classify(Some(8)) == 8
    assert classify(None) == -1
    print("unwrap_or ok")
}
"#);
    let p = Project::new(&source);
    p.cli("check", &["main.mg"], 0);
    accepts(&source);
    parity(&HOSTS, &source, "unwrap_or ok\n");
}

#[test]
fn lazy_default_in_a_nested_expression_still_reports_at_its_own_line() {
    let report = check(&option_program("let n = 1 + (v.unwrap_or(discard(move ticket)))\n    print(n)"), 1);
    assert!(report.contains("\"code\":\"linear_branch_mismatch\""), "{report}");
}

#[test]
fn unwrap_or_that_leaves_the_owner_alive_still_checks_the_following_consumption() {
    accepts(&option_program("print(v.unwrap_or(0))\n    consume(move ticket)"));
    accepts(&result_program("print(v.unwrap_or(0))\n    consume(move ticket)"));
    rejects(
        &option_program("print(v.unwrap_or(0))"),
        "linear_not_consumed",
    );
    rejects(
        &result_program("print(v.unwrap_or(0))"),
        "linear_not_consumed",
    );
}

#[test]
fn lazy_default_taking_a_non_linear_move_keeps_linear_accounting_intact() {
    let source = format!("{LINEAR}\n{}", r#"
fn absorb(move xs: [i64]) -> i64 {
    return xs.len()
}
fn main() needs { io } {
    let ticket = Ticket(id: 9)
    let some: Option<i64> = Some(2)
    let none: Option<i64> = None
    print(some.unwrap_or(absorb(move [1, 2])))
    print(none.unwrap_or(absorb(move [1, 2, 3])))
    consume(move ticket)
}
"#);
    accepts(&source);
    parity(&HOSTS, &source, "2\n3\n");
}
