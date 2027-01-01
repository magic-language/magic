use magic_compiler::prove::{ProofResult, prove_program};
use magic_compiler::{ast, check, lexer, parser::Parser};

#[track_caller]
fn prove(source: &str, name: &str) -> ProofResult {
    let tokens = lexer::lex(source).expect("Magic lexer");
    let mut program = Parser::new(tokens).parse_program().expect("Magic parser");
    let count = ast::assign_expr_ids(&mut program);
    let (diagnostics, info, concrete) = check::check_program(&program, count);
    assert!(diagnostics.is_empty(), "{diagnostics:?}\n{source}");
    let results = prove_program(&concrete, &info, false);
    let mut matches = results.iter().filter(|p| {
        p.func == name
            || (p.func.starts_with("__mg_handler_") && p.func.ends_with(&format!("_{name}")))
    });
    let target = matches
        .next()
        .unwrap_or_else(|| panic!("Missing proof for {name}: {results:?}"));
    assert!(matches.next().is_none(), "Ambiguous proof: {results:?}");
    assert!(
        !target.cached && results.iter().all(|p| p.func == target.func || p.passed),
        "{results:?}"
    );
    target.clone()
}

#[track_caller]
fn refute(source: &str, name: &str, obligation: &str) -> ProofResult {
    let p = prove(source, name);
    let reason = p.failure_reason.as_deref().unwrap_or_default();
    assert!(
        !p.passed && p.obligations > 0 && reason.contains(obligation) && reason.contains("z3: sat"),
        "{p:?}\n{source}"
    );
    p
}

#[test]
fn unchecked_fee_overflows_at_u8_max() {
    let p = refute(
        "fn fee(x: u8) -> u8 { ensures result > x; return x + 1 }",
        "fee",
        "overflow",
    );
    assert!(
        p.counterexample.contains(&("x".into(), "255".into())),
        "{p:?}"
    );
}

#[test]
fn u64_multiplication_cannot_wrap() {
    refute(
        "fn quote(n: u64) -> u64 { requires n == 9223372036854775808; ensures result >= n; return n * 2 }",
        "quote",
        "overflow",
    );
}

#[test]
fn underflow_in_postcondition_is_an_obligation() {
    refute(
        "fn refund(n: u32) -> u32 { ensures result - 1 < n; return n }",
        "refund",
        "ensures trap",
    );
}

#[test]
fn signed_minimum_cannot_be_negated() {
    refute(
        "fn negate(x: i32) -> i32 { ensures true; return -x }",
        "negate",
        "overflow",
    );
}

#[test]
fn minimum_divided_by_minus_one_traps() {
    refute(
        "fn divide(x: i64) -> i64 { requires x == -9223372036854775808; ensures true; return x / -1 }",
        "divide",
        "overflow",
    );
}

#[test]
fn minimum_remainder_minus_one_traps() {
    refute(
        "fn remainder(x: i64) -> i64 { requires x == -9223372036854775808; ensures result == 0; return x % -1 }",
        "remainder",
        "overflow",
    );
}

#[test]
fn zero_divisor_is_reachable() {
    refute(
        "fn ratio(n: i64) -> i64 { ensures true; return 9 / n }",
        "ratio",
        "zero",
    );
}

#[test]
fn negative_dividend_does_not_give_euclidean_modulo() {
    refute(
        "fn rem(x: i64) -> i64 { requires x == -7; ensures result == 2; return x % 3 }",
        "rem",
        "ensures",
    );
}

#[test]
fn negative_divisor_does_not_set_remainder_sign() {
    refute(
        "fn rem(x: i64) -> i64 { requires x == 7; ensures result == -1; return x % -3 }",
        "rem",
        "ensures",
    );
}

#[test]
fn left_shift_by_width_traps() {
    refute(
        "fn shift(n: u8) -> u8 { requires n == 8; ensures true; return 1 << n }",
        "shift",
        "shift range",
    );
}

#[test]
fn negative_right_shift_traps() {
    refute(
        "fn shift(x: i32, n: i32) -> i32 { requires n == -1; ensures true; return x >> n }",
        "shift",
        "shift range",
    );
}

#[test]
fn shift_in_a_callee_precondition_cannot_be_assumed_safe() {
    refute(
        r#"
fn mask(n: u32) -> bool { requires (1 << n) > 0; return true }
fn bad() -> bool { ensures result; return mask(32) }
"#,
        "bad",
        "requires trap",
    );
}

#[test]
fn narrowing_in_requires_cannot_discard_valid_inputs() {
    let p = refute(
        r#"
fn price(x: i64) -> i64 {
    requires x >= 0 and x <= 256
    requires u8(x) == 0
    ensures result == 0
    return x
}
"#,
        "price",
        "ensures",
    );
    assert!(
        p.counterexample.contains(&("x".into(), "256".into())),
        "{p:?}"
    );
}

#[test]
fn cast_in_struct_invariant_does_not_strengthen_entry_facts() {
    refute(
        r#"
struct Lot { units: i64; invariant u8(units) == 0 }
fn units_of(lot: Lot) -> i64 {
    requires lot.units == 256
    ensures result == 0
    return lot.units
}
"#,
        "units_of",
        "ensures",
    );
}

#[test]
fn push_must_check_length_before_assuming_growth() {
    refute(
        r#"
fn grow(mut xs: [bool]) {
    requires xs.len() == 9223372036854775807
    ensures false
    xs.push(true)
}
"#,
        "grow",
        "length",
    );
}

#[track_caller]
fn rejects_alias(source: &str) {
    let p = prove(source, "overwrite");
    let reason = p.failure_reason.as_deref().unwrap_or_default();
    assert!(
        !p.passed
            && (reason.contains("aliased collection")
                || (reason.contains("ensures") && reason.contains("z3: sat"))),
        "{p:?}"
    );
}

#[test]
fn slice_parameters_may_share_storage() {
    rejects_alias(
        r#"
fn overwrite(mut a: [i64], b: [i64]) -> i64 {
    requires a.len() == 1 and b.len() == 1 and b[0] == 0
    ensures result == 0
    a[0] = 9
    return b[0]
}
"#,
    );
}

#[test]
fn sibling_fields_may_share_storage() {
    rejects_alias(
        r#"
struct Book { debit: [i64]; credit: [i64] }
fn overwrite(mut book: Book) {
    requires book.debit.len() == 1 and book.credit.len() == 1 and book.credit[0] == 0
    ensures book.credit[0] == 0
    book.debit[0] = 9
}
"#,
    );
}

#[test]
fn helper_write_through_parameter_may_change_field() {
    rejects_alias(
        r#"
struct Book { entries: [i64] }
fn set(mut slot: i64) { slot = 9 }
fn overwrite(mut xs: [i64], book: Book) -> i64 {
    requires xs.len() == 1 and book.entries.len() == 1 and book.entries[0] == 0
    ensures result == 0
    set(mut xs[0])
    return book.entries[0]
}
"#,
    );
}

#[test]
fn while_condition_write_survives_the_final_test() {
    refute(
        r#"
fn stop(mut n: i64) -> bool { n = 1; return false }
fn run() -> i64 {
    ensures result == 0
    let mut n = 0
    while stop(mut n) { invariant true }
    return n
}
"#,
        "run",
        "ensures",
    );
}

#[test]
fn loop_helper_cannot_leave_a_stale_field_fact() {
    refute(
        r#"
struct Queue { cost: i64; id: i64 }
fn reset(mut value: i64) { value = 0 }
fn clear(mut q: Queue) {
    requires q.cost == 1
    ensures q.cost == old(q.cost)
    for i in 0..2 {
        invariant true
        reset(mut q.cost)
    }
}
"#,
        "clear",
        "ensures",
    );
}

#[test]
fn loop_index_write_invalidates_old_data() {
    refute(
        r#"
fn erase(mut xs: [i64]) {
    requires xs.len() == 1 and xs[0] == 4
    ensures xs[0] == old(xs[0])
    let mut i = 0
    while i < 1 {
        invariant 0 <= i and i <= 1
        xs[i] = 0
        i += 1
    }
}
"#,
        "erase",
        "ensures",
    );
}

#[test]
fn invariant_must_hold_after_the_update_even_if_repaired() {
    refute(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
fn repair(mut a: Account) {
    ensures a.balance == 0
    a.balance = -1
    a.balance = 0
}
"#,
        "repair",
        "invariant",
    );
}

#[test]
fn local_invariant_violation_cannot_escape_proof_selection() {
    refute(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
fn corrupt() -> i64 {
    let mut a = Account(balance: 1)
    a.balance = -1
    return a.balance
}
"#,
        "corrupt",
        "invariant",
    );
}

#[test]
fn old_refers_to_entry_even_after_multiple_writes() {
    refute(
        r#"
fn replace(mut x: i64) {
    requires x == 4
    ensures old(x) == 5
    x = 5
    x = 6
}
"#,
        "replace",
        "ensures",
    );
}

#[test]
fn old_uses_the_call_snapshot_inside_an_assumed_contract() {
    refute(
        r#"
fn bump(mut x: i64) {
    requires x < 100
    ensures x == old(x) + 1
    x += 1
}
fn twice(mut x: i64) {
    requires x == 0
    ensures x == old(x) + 1
    bump(mut x)
    bump(mut x)
}
"#,
        "twice",
        "ensures",
    );
}

#[test]
fn match_binder_inside_old_cannot_resolve_to_shadowed_parameter() {
    refute(
        r#"
fn lookup(k: i64, p: Option<i64>, xs: [i64]) -> bool {
    requires k == 0 and p.is_some() and p.unwrap_or(0) == 1
    requires xs.len() == 2 and xs[0] == 3 and xs[1] == 4
    ensures match p { Some(k) => old(xs[k]) == 3, None => false }
    return true
}
"#,
        "lookup",
        "ensures",
    );
}

#[test]
fn effect_provider_nul_symbol_is_distinct_from_visible_parameter() {
    let p = refute(
        r#"
effect Fee { fn rate() -> i64 }
struct Tariff { cents: i64 }
impl Fee for Tariff { fn rate(self) -> i64 { return self.cents } }
fn quote(provider_1: Tariff) -> i64 needs { Fee } {
    requires provider_1.cents == 7
    ensures result == provider_1.cents
    return Fee.rate()
}
fn main() needs { io } {
    handle Fee with Tariff(cents: 8) { print(quote(Tariff(cents: 7))) }
}
"#,
        "quote",
        "ensures",
    );
    assert!(
        p.counterexample
            .contains(&("provider_1.cents".into(), "7".into())),
        "{p:?}"
    );
    assert!(
        p.counterexample
            .iter()
            .all(|(k, _)| !k.contains('\0') && !k.contains("~00")),
        "{p:?}"
    );
}

#[test]
fn smt_reserved_parameter_in_effect_contract_has_a_real_model() {
    let p = refute(
        r#"
effect Fee { fn rate() -> i64 }
struct Tariff { cents: i64 }
impl Fee for Tariff { fn rate(self) -> i64 { return 2 } }
fn quote(as: i64) -> i64 needs { Fee } {
    requires as == 3
    ensures result == as
    return Fee.rate()
}
fn main() needs { io } {
    handle Fee with Tariff(cents: 2) { print(quote(3)) }
}
"#,
        "quote",
        "ensures",
    );
    assert!(
        p.counterexample.contains(&("as".into(), "3".into())),
        "{p:?}"
    );
}

#[test]
fn quotes_backslash_newline_and_nul_are_data() {
    refute(
        r#"
fn text() -> str {
    ensures result == "a\"\\\n\0b"
    return "a\"\\\n\0c"
}
"#,
        "text",
        "ensures",
    );
}

#[test]
fn out_of_bounds_slice_is_not_a_shorter_list() {
    refute(
        r#"
fn cut(xs: [u8]) -> [u8] {
    requires xs.len() == 2
    ensures true
    return xs[1..3]
}
"#,
        "cut",
        "bounds",
    );
}

#[test]
fn negative_balance_via_contracted_field_update_is_rejected() {
    refute(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
fn lower(mut x: i64) {
    requires x >= 0
    ensures x == old(x) - 1
    x -= 1
}
fn take(mut a: Account) {
    requires a.balance == 0
    ensures true
    lower(mut a.balance)
}
"#,
        "take",
        "invariant",
    );
}
