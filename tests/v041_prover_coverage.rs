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

#[track_caller]
fn verifies(source: &str, name: &str) {
    let p = prove(source, name);
    assert!(
        p.passed && p.obligations > 0 && p.failure_reason.is_none() && p.counterexample.is_empty(),
        "{p:?}\n{source}"
    );
}

#[track_caller]
fn witness(p: &ProofResult, name: &str, value: &str) {
    assert!(
        p.counterexample.contains(&(name.into(), value.into())),
        "{p:?}"
    );
    assert!(
        p.counterexample
            .iter()
            .all(|(key, _)| !key.contains(['$', '\0'])),
        "{p:?}"
    );
}

#[test]
fn option_match_refines_both_tags_and_payload() {
    verifies(
        r#"
fn amount(p: Option<i64>) -> i64 {
    ensures p.is_some() => result == p.unwrap_or(0)
    ensures p.is_none() => result == -1
    return match p { Some(n) => n, None => -1 }
}
"#,
        "amount",
    );
}

#[test]
fn result_match_preserves_error_and_success_payloads() {
    verifies(
        r#"
fn copy(r: Result<i64, i64>) -> Result<i64, i64> {
    ensures result == r
    match r {
        Ok(v) { assert r.is_ok(); return Ok(v) }
        Err(e) { assert r.is_err(); return Err(e) }
    }
}
"#,
        "copy",
    );
}

#[test]
fn wrong_match_arm_is_reachable() {
    refute(
        r#"
fn amount(p: Option<i64>) -> i64 {
    ensures p.is_none() => result == 0
    return match p { Some(n) => n, None => -1 }
}
"#,
        "amount",
        "ensures",
    );
}

#[test]
fn option_try_carries_the_success_guard_and_the_none_return() {
    verifies(
        r#"
fn next(p: Option<u8>) -> Option<u8> {
    requires p.is_none() or p.unwrap_or(0) < 255
    ensures result.is_none() == p.is_none()
    ensures p.is_some() => result.unwrap_or(0) == p.unwrap_or(0) + 1
    let n = p?
    assert p.is_some()
    return Some(n + 1)
}
"#,
        "next",
    );
}

#[test]
fn option_try_cannot_hide_none() {
    refute(
        "fn bad(p: Option<i64>) -> Option<i64> { ensures result.is_some(); let n = p?; return Some(n) }",
        "bad",
        "ensures",
    );
}

#[test]
fn result_try_preserves_error_and_mutation_order() {
    verifies(
        r#"
fn settle(mut pending: i64, r: Result<i64, i64>) -> Result<i64, i64> {
    ensures result == r
    ensures result.is_err() => pending == old(pending)
    ensures result.is_ok() => pending == 0
    let paid = r?
    assert r.is_ok()
    pending = 0
    return Ok(paid)
}
"#,
        "settle",
    );
}

#[test]
fn result_try_does_not_undo_an_earlier_write() {
    refute(
        r#"
fn settle(mut pending: i64, r: Result<i64, i64>) -> Result<i64, i64> {
    requires pending > 0
    ensures result.is_err() => pending == old(pending)
    pending = 0
    let paid = r?
    return Ok(paid)
}
"#,
        "settle",
        "ensures",
    );
}

#[test]
fn handler_with_reserved_name_proves_true_contract() {
    verifies(
        r#"
effect Fee { fn rate() -> i64 }
struct Tariff { cents: i64 }
impl Fee for Tariff { fn rate(self) -> i64 { return 2 } }
fn quote(as: i64) -> i64 needs { Fee } {
    requires as >= 0 and as <= 100
    ensures result == as + 2
    return as + Fee.rate()
}
fn main() needs { io } {
    handle Fee with Tariff(cents: 2) { print(quote(3)) }
}
"#,
        "quote",
    );
}

#[test]
fn string_byte_length_counts_nul_quotes_and_utf8() {
    verifies(
        r#"
fn label() -> str {
    ensures result == "é\"\\\n\0x"
    ensures result.len() == 7
    return "é\"\\\n\0x"
}
"#,
        "label",
    );
}

#[test]
fn byte_length_is_not_character_count() {
    refute(
        r#"fn bytes() -> i64 { ensures result == 4; return "café".len() }"#,
        "bytes",
        "ensures",
    );
}

#[test]
fn clamped_string_slices_and_split_utf8_boundaries() {
    verifies(
        r#"
fn split() -> i64 {
    ensures result == 3
    assert "café".slice(-2, 20).len() == 5
    assert "abc".slice(2, 1).len() == 0
    return "é".slice(0, 1).len()
}
"#,
        "split",
    );
}

#[test]
fn full_string_slice_and_concatenation_in_a_loop() {
    verifies(
        r#"
fn suffix(s: str, n: i64) -> str {
    requires s.len() <= 1024 and n >= 0 and n <= 10
    ensures result.len() == s.len() + n
    let mut out = s[0..s.len()]
    let mut i = 0
    while i < n {
        invariant 0 <= i and i <= n
        invariant out.len() == s.len() + i
        out = out + "!"
        i += 1
    }
    return out
}
"#,
        "suffix",
    );
}

#[test]
fn list_slice_projects_bounds_and_elements() {
    verifies(
        r#"
fn window(xs: [i64], lo: i64, hi: i64) -> [i64] {
    requires 0 <= lo and lo <= hi and hi <= xs.len()
    ensures result.len() == hi - lo
    ensures forall k in 0..result.len() { result[k] == xs[lo + k] }
    return xs[lo..hi]
}
"#,
        "window",
    );
}

#[test]
fn list_slice_end_is_exclusive() {
    refute(
        "fn cut(xs: [u8]) -> i64 { requires xs.len() >= 3; ensures result == 3; return xs[1..3].len() }",
        "cut",
        "ensures",
    );
}

#[test]
fn push_preserves_prefix_and_establishes_new_tail() {
    verifies(
        r#"
fn append(mut xs: [i64], v: i64) {
    requires xs.len() < 100
    ensures xs.len() == old(xs.len()) + 1
    ensures forall k in 0..old(xs.len()) { xs[k] == old(xs[k]) }
    ensures xs[old(xs.len())] == v
    xs.push(v)
}
"#,
        "append",
    );
}

#[test]
fn push_changes_length() {
    refute(
        "fn bad(mut xs: [i64]) { requires xs.len() == 0; ensures xs.len() == old(xs.len()); xs.push(1) }",
        "bad",
        "ensures",
    );
}

#[test]
fn while_push_tracks_function_entry_even_after_a_prior_push() {
    verifies(
        r#"
fn enqueue(mut xs: [i64], n: i64) {
    requires xs.len() < 100 and n >= 0 and n <= 10
    ensures xs.len() == old(xs.len()) + 1 + n
    xs.push(0)
    let mut i = 0
    while i < n {
        invariant i >= 0 and i <= n
        invariant xs.len() == old(xs.len()) + 1 + i
        xs.push(i)
        i += 1
    }
}
"#,
        "enqueue",
    );
}

#[test]
fn wrong_entry_snapshot_fails_invariant_initialization() {
    refute(
        r#"
fn enqueue(mut xs: [i64], n: i64) {
    requires xs.len() < 100 and n >= 0 and n <= 10
    ensures true
    xs.push(0)
    let mut i = 0
    while i < n {
        invariant i >= 0 and i <= n
        invariant xs.len() == old(xs.len()) + i
        xs.push(i)
        i += 1
    }
}
"#,
        "enqueue",
        "base case",
    );
}

#[test]
fn queue_price_frames_rate_and_unmodified_local() {
    verifies(
        r#"
struct Queue { rate: i64; total: i64 }
fn price(mut q: Queue, n: i64) -> i64 {
    requires 0 <= n and n <= 20 and 0 <= q.rate and q.rate <= 100
    ensures q.rate == old(q.rate) and result == n * old(q.rate)
    let rate = q.rate
    q.total = 0
    let mut i = 0
    while i < n {
        invariant 0 <= i and i <= n
        invariant q.total == rate * i
        q.total += q.rate
        i += 1
    }
    return q.total
}
"#,
        "price",
    );
}

#[test]
fn bounded_for_preserves_ledger_total_and_unwritten_field() {
    verifies(
        r#"
struct Ledger { balance: i64; paid: i64; id: i64 }
fn transfer(mut a: Ledger, n: i64) {
    requires 0 <= n and n <= a.balance and a.balance <= 1000
    requires 0 <= a.paid and a.paid <= 1000
    ensures a.balance + a.paid == old(a.balance) + old(a.paid)
    ensures a.id == old(a.id)
    for i in 0..n {
        invariant a.balance == old(a.balance) - i
        invariant a.paid == old(a.paid) + i
        a.balance -= 1
        a.paid += 1
    }
}
"#,
        "transfer",
    );
}

#[test]
fn for_prefix_is_sorted_and_nonnegative() {
    verifies(
        r#"
fn indices(mut xs: [i64]) {
    requires xs.len() <= 32
    ensures xs.len() == old(xs.len())
    ensures forall k in 0..xs.len() { xs[k] >= 0 and (k == 0 or xs[k - 1] <= xs[k]) }
    for i in 0..xs.len() {
        invariant forall k in 0..i { xs[k] == k }
        invariant forall k in 0..i { xs[k] >= 0 and (k == 0 or xs[k - 1] <= xs[k]) }
        xs[i] = i
    }
}
"#,
        "indices",
    );
}

#[test]
fn bounded_prefix_conserves_each_pair() {
    verifies(
        r#"
struct Pair { left: i64; right: i64 }
fn exchange(mut rows: [Pair]) {
    requires rows.len() <= 16
    requires forall k in 0..rows.len() { 0 <= rows[k].left and rows[k].left <= 100 and 0 <= rows[k].right and rows[k].right <= 100 }
    ensures forall k in 0..rows.len() { rows[k].left + rows[k].right == old(rows[k].left) + old(rows[k].right) }
    for i in 0..rows.len() {
        invariant forall k in 0..i { rows[k].left + rows[k].right == old(rows[k].left) + old(rows[k].right) }
        invariant forall k in i..rows.len() { rows[k] == old(rows[k]) }
        rows[i] = Pair(left: rows[i].right, right: rows[i].left)
    }
}
"#,
        "exchange",
    );
}

#[test]
fn negative_element_breaks_inductive_prefix() {
    refute(
        r#"
fn fill(mut xs: [i64]) {
    requires xs.len() == 2
    ensures forall k in 0..xs.len() { xs[k] >= 0 }
    for i in 0..xs.len() {
        invariant forall k in 0..i { xs[k] >= 0 }
        xs[i] = -1
    }
}
"#,
        "fill",
        "inductive step",
    );
}

#[test]
fn empty_range_keeps_original_state() {
    verifies(
        r#"
fn empty(n: i64) -> i64 {
    requires n <= 0
    ensures result == 5
    let mut sum = 5
    for i in 0..n { invariant sum == i; sum = 1 }
    return sum
}
"#,
        "empty",
    );
}

#[test]
fn account_constructor_and_mutating_method_enforce_balance() {
    verifies(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
impl Account {
    fn debit(mut self, n: i64) {
        requires 0 <= n and n <= self.balance
        ensures self.balance == old(self.balance) - n
        self.balance -= n
    }
}
fn purchase(start: i64, n: i64) -> Account {
    requires 0 <= n and n <= start
    ensures result.balance == start - n
    let mut a = Account(balance: start)
    a.debit(n)
    return a
}
"#,
        "purchase",
    );
}

#[test]
fn negative_balance_fails_at_construction() {
    refute(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
fn open() -> Account { ensures true; return Account(balance: -1) }
"#,
        "open",
        "construction",
    );
}

#[test]
fn mut_self_cannot_overdraw() {
    refute(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
impl Account {
    fn debit(mut self) {
        requires self.balance == 0
        self.balance -= 1
    }
}
"#,
        "Account__debit",
        "invariant",
    );
}

#[test]
fn unsigned_masks_and_wrapping_are_width_specific() {
    verifies(
        r#"
fn flags(x: u8) -> u8 {
    ensures result <= 15
    ensures wrapping_add(u32(4294967295), u32(1)) == 0
    return x & 15
}
"#,
        "flags",
    );
}

#[test]
fn unsigned_shift_can_reach_the_high_bit() {
    verifies(
        r#"
fn top(x: u32) -> u32 {
    ensures result <= 1
    ensures x == 4294967295 => result == 1
    return x >> 31
}
"#,
        "top",
    );
}

#[test]
fn u64_maximum_fits_and_high_bit_survives() {
    verifies(
        r#"
fn tag(x: u64) -> u64 {
    requires x == 18446744073709551615
    ensures result == 9223372036854775808
    return x & 9223372036854775808
}
"#,
        "tag",
    );
}

#[test]
fn signed_right_shift_extends_sign() {
    verifies(
        "fn sign(x: i32) -> i32 { requires x < 0; ensures result == -1; return x >> 31 }",
        "sign",
    );
}

#[test]
fn i64_division_truncates_toward_zero_for_both_signs() {
    verifies(
        r#"
fn split(x: i64) -> i64 {
    requires x == -7 or x == 7
    ensures result * -3 + x % -3 == x
    ensures x < 0 => result == 2 and x % -3 == -1
    ensures x > 0 => result == -2 and x % -3 == 1
    return x / -3
}
"#,
        "split",
    );
}

#[test]
fn invalid_mask_bound_has_a_concrete_witness() {
    let p = refute(
        "fn flags(x: u8) -> u8 { requires x <= 15; ensures result < 15; return x & 15 }",
        "flags",
        "ensures",
    );
    witness(&p, "x", "15");
}

#[test]
fn counterexample_names_signed_input_boolean_and_nested_field() {
    let p = refute(
        r#"
struct Account { balance: i64 }
struct Order { account: Account }
fn post(o: Order, adjustment: i64, enabled: bool) -> i64 {
    requires o.account.balance == 2 and adjustment == -3 and enabled
    ensures result >= 0
    return if enabled { o.account.balance + adjustment } else { 0 }
}
"#,
        "post",
        "ensures",
    );
    witness(&p, "o.account.balance", "2");
    witness(&p, "adjustment", "-3");
    witness(&p, "enabled", "true");
}

#[test]
fn counterexample_names_slice_length_without_solver_suffixes() {
    let p = refute(
        "fn count(xs: [u8]) -> i64 { requires xs.len() == 2; ensures result < 2; return xs.len() }",
        "count",
        "ensures",
    );
    witness(&p, "xs.len()", "2");
}

#[test]
fn counterexample_names_local_at_failing_assertion() {
    let p = refute(
        r#"
fn cost(rate: i64) -> i64 {
    requires rate == 4
    ensures result == rate * 3
    let total = rate * 3
    assert total < 12
    return total
}
"#,
        "cost",
        "assert",
    );
    witness(&p, "rate", "4");
    witness(&p, "total", "12");
}

#[test]
fn narrow_cast_uses_low_bits_for_both_signs() {
    verifies(
        r#"
fn masked(x: i64) -> u8 {
    requires -1 <= x and x <= 256
    ensures x == -1 => result == 255
    ensures x == 256 => result == 0
    ensures (x >= 0 and x < 256) => i64(result) == x
    return u8(x)
}
"#,
        "masked",
    );
}

#[test]
fn contracted_field_update_uses_the_proved_postcondition() {
    verifies(
        r#"
struct Account { balance: i64; invariant balance >= 0 }
fn lower(mut x: i64) {
    requires x > 0
    ensures x == old(x) - 1
    x -= 1
}
fn take(mut a: Account) {
    requires a.balance > 0
    ensures a.balance == old(a.balance) - 1
    lower(mut a.balance)
}
"#,
        "take",
    );
}

#[test]
fn match_payload_indexes_the_entry_array() {
    verifies(
        r#"
fn lookup(k: i64, p: Option<i64>, mut xs: [i64]) {
    requires k == 0 and p.is_some() and p.unwrap_or(0) == 1
    requires xs.len() == 2 and xs[0] == 3 and xs[1] == 4
    ensures match p { Some(k) => old(xs[k]) == 4, None => false }
    xs[1] = 9
}
"#,
        "lookup",
    );
}

#[test]
fn option_string_payload_is_measured_only_on_success() {
    verifies(
        r#"
fn size(p: Option<str>) -> Option<i64> {
    ensures result.is_none() == p.is_none()
    ensures p.is_some() => result.unwrap_or(-1) == p.unwrap_or("").len()
    let s = p?
    return Some(s.len())
}
"#,
        "size",
    );
}

#[test]
fn result_string_error_survives_propagation() {
    verifies(
        r#"
fn relay(r: Result<i64, str>) -> Result<i64, str> {
    ensures result == r
    let amount = r?
    return Ok(amount)
}
"#,
        "relay",
    );
}

#[test]
fn fresh_lists_allow_independent_writes() {
    verifies(
        r#"
struct Book { debit: [i64]; credit: [i64] }
fn post() -> i64 {
    ensures result == 9
    let mut book = Book(debit: [0], credit: [0])
    book.debit[0] = 9
    return book.debit[0] - book.credit[0]
}
"#,
        "post",
    );
}

#[test]
fn counterexample_names_loop_index_at_failed_step() {
    let p = refute(
        r#"
fn fill() -> i64 {
    ensures result == 3
    let mut total = 0
    for i in 0..3 {
        invariant total == i
        if i != 2 { total += 1 }
    }
    return total
}
"#,
        "fill",
        "inductive step",
    );
    witness(&p, "i", "2");
    witness(&p, "total", "2");
}
