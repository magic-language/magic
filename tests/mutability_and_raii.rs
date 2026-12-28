pub mod common;

use common::{HOSTS, Project, accepts, parity, rejects};
use std::fs;

#[test]
fn opt_in_parameters_leave_legacy_aliasing_and_explicit_writes_intact() {
    parity(&HOSTS, r#"
fn legacy(xs: [i64]) { xs.push(5) }
fn sum(readonly xs: [i64]) -> i64 {
    let mut total = 0
    for n in xs { total += n }
    return total
}
fn combine(readonly a: [i64], readonly b: [i64]) -> i64 { return sum(a) + sum(b) }
fn increment(noalias readonly src: [i64], mut dst: [i64]) {
    for i in 0..src.len() { dst[i] = src[i] + 1 }
}
fn main() needs { io } {
    let values = [1, 2]
    let alias = values
    legacy(alias)
    let mut other = values.copy()
    increment(values, mut other)
    assert values == [1, 2, 5] and other == [2, 3, 6]
    print(combine(values, alias), sum(other))
}
"#, "16 11\n");
}

#[test]
fn readonly_is_deep_across_copies_of_references_callbacks_and_helpers() {
    let defs = r#"
struct Batch { rows: [[i64]] }
fn grow(xs: [i64]) { xs.push(9) }
fn relay(xs: [i64]) { grow(xs) }
fn write(mut xs: [i64]) { xs[0] = 2 }
fn edit(xs: [i64], n: i64) -> i64 { xs.push(n); return n }
"#;
    for f in [
        "fn bad(readonly xs: [i64]) { xs[0] = 2 }",
        "fn bad(readonly xs: [i64]) { xs.push(2) }",
        "fn bad(readonly xs: [i64]) { let a = xs; a.extend([1]) }",
        "fn bad(readonly xs: [i64]) { let mut a = xs; write(mut a) }",
        "fn bad(readonly xs: [i64]) { let a = xs; relay(a) }",
        "fn bad(readonly xs: [i64]) { let ys = [1].map(|n| edit(xs, n)) }",
        "fn bad(readonly b: Batch) { let a = b.rows[0]; a.push(1) }",
        "fn bad(readonly m: Map<str, [i64]>) { m.set(\"a\", [1]) }",
        "fn bad(readonly m: Map<str, [i64]>) { match m.get(\"a\") { Some(a) { a.push(1) } None {} } }",
        "fn bad(readonly m: Map<str, i64>) { let _ = m.reserve(256) }",
        "fn bad(readonly s: Set<i64>) { s.insert(1) }",
    ] {
        rejects(&format!("{defs}\n{f}"), "readonly_mutation");
    }
    accepts("fn ok(readonly xs: [i64]) -> [i64] { let a = xs.copy(); a.push(5); return a }");
}

#[test]
fn readonly_cannot_return_or_publish_an_alias() {
    for source in [
        "fn bad(readonly a: [i64]) -> [i64] { return a }",
        "fn bad(readonly a: [[i64]]) -> [i64] { return a[0] }",
        "fn bad(readonly a: [i64], b: [[i64]]) { b.push(a) }",
        "fn bad(readonly a: [i64], ch: chan<[i64]>) needs { async } { send(ch, a) }",
    ] {
        rejects(source, "readonly_escape");
    }
}

#[test]
fn noalias_requires_proof_even_for_two_readers() {
    let defs = r#"
fn pair(noalias readonly a: [i64], readonly b: [i64]) -> i64 { return a[0] + b[0] }
fn identity(xs: [i64]) -> [i64] { return xs }
"#;
    for expr in ["a", "identity(a)", "rows[0]", "if flag { a } else { [7] }"] {
        rejects(&format!("{defs}\nfn bad(flag: bool) {{ let a = [1]; let rows = [a]; let n = pair(a, {expr}) }}"), "noalias_overlap");
    }
    rejects(&format!("{defs}\nfn bad(a: [i64], b: [i64]) -> i64 {{ return pair(a, b) }}"), "noalias_overlap");
    accepts(&format!("{defs}\nfn ok(a: [i64]) -> i64 {{ return pair(a, a.copy()) }}"));
    rejects("fn both(noalias readonly a: [i64], mut b: [i64]) { b[0] = a[0] } fn bad() { let mut x = [1]; both(x, mut x) }", "noalias_overlap");
}

#[test]
fn native_exclusive_input_is_const_restrict_and_shared_readers_are_unrestricted() {
    let p = Project::new(r#"
fn exclusive(noalias readonly src: [i64], readonly keys: [i64]) -> i64 {
    let mut n = 0
    for k in keys { n += src[k] }
    return n
}
fn shared(readonly src: [i64], readonly keys: [i64]) -> i64 {
    let mut n = 0
    for k in keys { n += src[k] }
    return n
}
fn main() needs { io } {
    let a = [black_box(0), 1]
    let b = [1, 0]
    print(exclusive(a, b), shared(a, a))
}
"#);
    let out = p.magic("build").args(["--release", "main.mg", "-o", "audit"])
        .env("MAGIC_CC_SINGLE_TU", "1").env("MAGIC_CC_FLAGS", "-save-temps=obj")
        .env("TMPDIR", &p.0).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let path = fs::read_dir(&p.0).unwrap().map(|f| f.unwrap().path())
        .find(|f| f.extension().is_some_and(|s| s == "i")).expect("missing Clang preprocessed unit");
    let c = fs::read_to_string(path).unwrap();
    for (name, count) in [("exclusive", 1), ("shared", 0)] {
        let key = format!("mg_fn_{name}(");
        let signature = c.lines().find(|s| s.contains(&format!("int64_t {key}"))).expect("missing function signature");
        let args = signature.split_once(&key).unwrap().1.split_once(')').unwrap().0;
        assert_eq!(args.matches("restrict").count(), count, "{signature}");
        if count == 1 {
            let src = args.split(',').next().unwrap();
            assert!(src.contains("const") && src.contains("int64_t") && src.contains('*') && src.contains("restrict"), "{signature}");
        }
    }
}

const LEASE: &str = r#"
linear struct Lease { id: i64 }
drop Lease(move resource) needs { io } {
    print("drop", resource.id)
    consume(move resource)
}
fn close(move x: Lease) needs { io } {
    print("close", x.id)
    consume(move x)
}
"#;

#[test]
fn scoped_drop_is_lifo_with_defer_and_observes_final_state() {
    parity(&HOSTS, &format!("{LEASE}\n{}", r#"
fn touch(mut x: Lease) { x.id += 10 }
fn work() needs { io } {
    scoped let mut a = Lease(id: 1)
    defer print("middle")
    scoped let b = Lease(id: 2)
    touch(mut a)
    if b.id == 2 {
        scoped let c = Lease(id: 3)
        print("using", c.id)
    }
    print("leaving")
}
fn main() needs { io } {
    work()
    let x = Lease(id: 4)
    close(move x)
}
"#), "using 3\ndrop 3\nleaving\ndrop 2\nmiddle\ndrop 11\nclose 4\n");
}

#[test]
fn successful_initialization_registers_one_cleanup_on_return_and_both_try_edges() {
    parity(&HOSTS, &format!("{LEASE}\n{}", r#"
fn acquire(ok: bool) -> Result<Lease, str> {
    if ok { return Ok(Lease(id: 2)) }
    return Err("open")
}
fn work(ok: bool, n: Result<i64, str>) -> Result<i64, str> needs { io } {
    scoped let first = Lease(id: 1)
    scoped let second = acquire(ok)?
    let value = n?
    if value == 0 { return Ok(first.id) }
    return Ok(value + second.id)
}
fn optional(x: Option<i64>) -> Option<i64> needs { io } {
    scoped let item = Lease(id: 3)
    let n = x?
    return Some(item.id + n)
}
fn main() needs { io } {
    assert work(false, Ok(1)) == Err("open")
    assert work(true, Err("read")) == Err("read")
    assert work(true, Ok(0)) == Ok(1)
    assert work(true, Ok(4)) == Ok(6)
    assert optional(None) == None and optional(Some(2)) == Some(5)
    print("done")
}
"#), "drop 1\ndrop 2\ndrop 1\ndrop 2\ndrop 1\ndrop 2\ndrop 1\ndrop 3\ndrop 3\ndone\n");
}

#[test]
fn loop_transfers_unwind_only_the_exited_bindings() {
    parity(&HOSTS, &format!("{LEASE}\n{}", r#"
fn main() needs { io } {
    scoped let outer = Lease(id: 10)
    for i in 0..5 {
        scoped let each = Lease(id: i)
        if i == 0 { continue }
        if i == 2 { break }
        print("body", each.id)
    }
    print("after", outer.id)
}
"#), "drop 0\nbody 1\ndrop 1\ndrop 2\nafter 10\ndrop 10\n");
}

#[test]
fn scoped_ownership_cannot_be_duplicated_moved_or_overwritten() {
    for stmt in [
        "consume(move x)",
        "close(move x)",
        "defer close(move x)",
        "x = Lease(id: 2)",
        "let other = x; close(move other)",
    ] {
        rejects(&format!("{LEASE}\nfn bad() needs {{ io }} {{ scoped let mut x = Lease(id: 1); {stmt} }}"), "scoped_move");
    }
    rejects(&format!("{LEASE}\nfn bad() -> Lease needs {{ io }} {{ scoped let x = Lease(id: 1); return x }}"), "scoped_move");
    rejects(&format!("{LEASE}\nfn bad() {{ let x = Lease(id: 1) }}"), "linear_not_consumed");
    rejects(&format!("{LEASE}\nfn bad() needs {{ io }} {{ let x = Lease(id: 1); close(move x); close(move x) }}"), "use_after_move");
}

#[test]
fn finalizers_are_unique_linear_consumers_with_checked_effects() {
    rejects("linear struct H { n: i64 } fn bad() { scoped let x = H(n: 1) }", "missing_drop");
    rejects("struct H { n: i64 } drop H(move h) {}", "invalid_drop");
    rejects("linear struct H { n: i64 } drop H(move h) {}", "linear_not_consumed");
    rejects(&format!("{LEASE}\ndrop Lease(move x) {{ consume(move x) }}"), "duplicate_drop");
    rejects(&format!("{LEASE}\nfn bad() {{ scoped let x = Lease(id: 1) }}"), "missing_capability");
    rejects(r#"
linear struct H { n: i64 }
drop H(move h) needs { clock } { sleep_ms(1); consume(move h) }
fn bad(m: Mutex<i64>) needs { clock } {
    lock m as n { scoped let h = H(n: n) }
}
"#, "suspend_in_lock");
}

#[test]
fn try_cleanup_retires_a_real_listener_before_control_reaches_the_caller() {
    parity(&HOSTS, r#"
linear struct Server { raw: i64 }
drop Server(move s) needs { net } {
    http_close(s.raw)
    consume(move s)
}
fn run_once(handle: i64, outcome: Result<bool, str>) -> Result<bool, str> needs { net } {
    scoped let server = Server(raw: handle)
    assert http_local_port(server.raw)? > 0
    let ok = outcome?
    return Ok(ok)
}
fn exercise() -> Result<bool, str> needs { net } {
    let a = http_listen("127.0.0.1:0")?
    assert run_once(a, Err("stop")) == Err("stop")
    assert http_local_port(a).is_err()
    let b = http_listen("127.0.0.1:0")?
    assert run_once(b, Ok(true))?
    assert http_local_port(b).is_err()
    return Ok(true)
}
fn main() needs { io, net } { assert exercise() == Ok(true); print("closed") }
"#, "closed\n");
}
